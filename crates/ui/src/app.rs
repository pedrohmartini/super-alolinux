//! Janela principal: estado (CallModel) → widgets. Toda a lógica de estado fica no `core`.

mod contacts;
mod eventlog;
mod plugins;
mod quality;

use crate::background::{self, Background, TrayEvent};
use crate::settings::{self, Preview, SavedSettings, SettingsHandle};
use adw::prelude::*;
use alolinux_core::contacts::{contacts_path, Contacts};
use alolinux_core::dialing;
use alolinux_core::plugins::{CallFeed, PluginDirs, PluginHost, PluginInfo, PluginUpdate};
use alolinux_core::secrets::{
    apply_saved_settings as settings_store, secret_key, SecretStore, SystemKeyring,
};
use alolinux_core::store::{self, History, HistoryEntry};
use alolinux_core::{
    call_ended_text, call_state_text, enumerate_audio_devices, registration_text, AudioDevice,
    Backend, BackendEvent, CallId, CallInfo, CallModel, Command, Config, Notice, Registration,
    SessionOptions,
};
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

const KEYS: [&str; 12] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "*", "0", "#"];
/// Acesso à caixa postal no FreePBX/Asterisk (padrão `*97`).
const VOICEMAIL_NUMBER: &str = "*97";
const NOTIFICATION_ID: &str = "incoming-call";

/// Conclui o salvamento: recebe o resultado do chaveiro (`None` = ainda sem resposta).
type FinishSave = dyn Fn(Option<Result<(), String>>);

/// Pasta das gravações: `$ALOLINUX_RECORDINGS_DIR` (testes) ou `Super AloLinux` dentro da
/// pasta de músicas do usuário.
fn recordings_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("ALOLINUX_RECORDINGS_DIR") {
        return PathBuf::from(d);
    }
    glib::user_special_dir(glib::UserDirectory::Music)
        .unwrap_or_else(glib::home_dir)
        .join("Super AloLinux")
}

/// Arquivo do registro de eventos, na pasta de dados do programa.
pub fn event_log_path() -> Option<PathBuf> {
    store::data_dir().map(|d| d.join("eventos.log"))
}

/// Data e hora locais de cada linha do registro.
pub fn log_timestamp() -> String {
    glib::DateTime::now_local()
        .and_then(|d| d.format("%d/%m/%Y %H:%M:%S"))
        .map(|s| s.to_string())
        .unwrap_or_default()
}

struct Widgets {
    window: adw::ApplicationWindow,
    toasts: adw::ToastOverlay,
    stack: gtk::Stack,
    // página de discagem
    reg_label: gtk::Label,
    /// Bolinha de estado + nome de exibição/ramal; abre o menu conectar/desconectar.
    account_button: gtk::MenuButton,
    account_dot: gtk::Label,
    account_name: gtk::Label,
    connect_button: gtk::Button,
    entry: gtk::Entry,
    /// "Será discado: 0 1130000000", quando o prefixo de linha externa entra no número.
    dial_hint: gtk::Label,
    dial_button: gtk::Button,
    /// Contatos que casam com o que está no campo de discagem.
    suggestions: gtk::ListBox,
    /// Aparece quando há recados novos na caixa postal; liga para o acesso à caixa postal.
    voicemail_button: gtk::Button,
    // página de chamada
    avatar: adw::Avatar,
    peer: gtk::Label,
    state: gtk::Label,
    /// Qualidade do áudio, na barra de título (aparece com a conversa em andamento).
    quality_button: gtk::Button,
    reg_label_call: gtk::Label,
    in_call_controls: gtk::Box,
    /// Ganho do microfone e volume do fone, abaixo dos botões da chamada (em %).
    levels: gtk::Box,
    mic_meter: Meter,
    volume_meter: Meter,
    mic_scale: gtk::Scale,
    volume_scale: gtk::Scale,
    incoming_controls: gtk::Box,
    mute_button: gtk::ToggleButton,
    keypad_button: gtk::ToggleButton,
    record_button: gtk::Button,
    hold_button: gtk::Button,
    add_button: gtk::Button,
    transfer_button: gtk::Button,
    /// Abas da tela principal (Discar, Recentes, Favoritos, Contatos).
    views: adw::ViewStack,
    recents_list: gtk::ListBox,
    favorites_list: gtk::ListBox,
    contacts_list: gtk::ListBox,
    contacts_search: gtk::SearchEntry,
    new_contact_button: gtk::Button,
    clear_history_button: gtk::Button,
    /// Aviso de chamada em espera (outra chamada tocando durante a conversa).
    waiting_box: gtk::Box,
    waiting_label: gtk::Label,
    /// Lista das chamadas que colocamos em espera.
    held_box: gtk::Box,
    /// Teclado DTMF da tela de chamada e teclado da tela de discagem (preenchidos em `wire`).
    keypad: gtk::Grid,
    dial_keypad: gtk::Grid,
}

/// Como o aplicativo começou, em relação ao `config.toml`.
#[derive(Clone)]
pub enum Startup {
    Ready(Box<Config>),
    /// Primeira execução: o arquivo não existe.
    Missing,
    /// O arquivo existe, mas não pôde ser lido/validado.
    Broken(String),
}

/// Barra de nível: azul embaixo, amarelo no meio, vermelho perto do máximo.
#[derive(Clone)]
struct Meter {
    root: gtk::LevelBar,
}

impl Meter {
    fn new(tip: &str) -> Meter {
        Meter {
            root: crate::settings::level_bar(80, tip),
        }
    }

    fn reset(&self) {
        self.root.set_value(0.0);
    }

    /// Mostra o nível (0.0 a 1.0); a queda é gradual para a barra não tremer.
    fn set(&self, level: f32) {
        let v = (level as f64).clamp(0.0, 1.0).max(self.root.value() * 0.75);
        self.root.set_value(if v < 0.02 { 0.0 } else { v });
    }
}

#[derive(Clone, Copy)]
enum Level {
    MicGain,
    SpeakerVolume,
}

pub struct App {
    app: adw::Application,
    path: Option<PathBuf>,
    opts: SessionOptions,
    config: RefCell<Option<Config>>,
    startup_error: RefCell<Option<String>>,
    model: RefCell<CallModel>,
    backend: RefCell<Option<Backend>>,
    /// Identifica a sessão atual: eventos de sessões antigas (antes de salvar as
    /// configurações) são descartados.
    generation: Cell<u64>,
    tx: async_channel::Sender<(u64, BackendEvent)>,
    audio_devices: RefCell<Vec<AudioDevice>>,
    settings: RefCell<Option<SettingsHandle>>,
    dial_pending: Cell<bool>,
    /// Verdadeiro enquanto a tela atualiza os controles deslizantes (não é ação do usuário).
    syncing_levels: Cell<bool>,
    /// Contador para salvar o config.toml só depois que o controle para de mexer.
    level_save_gen: Cell<u64>,
    /// O usuário desconectou de propósito: não inicia sessão SIP até pedir para conectar.
    offline: Cell<bool>,
    /// Chamada recebida que o usuário acabou de recusar (para a frase do aviso).
    declined: Cell<Option<CallId>>,
    history: RefCell<History>,
    contacts: RefCell<Contacts>,
    history_path: Option<PathBuf>,
    contacts_path: Option<PathBuf>,
    /// O cadastro existe mas não pôde ser lido: nada é gravado por cima dele.
    contacts_error: Option<String>,
    /// Processos dos plugins (`None` sem pasta de dados).
    plugins: Option<PluginHost>,
    call_feed: RefCell<CallFeed>,
    plugin_list: RefCell<Vec<PluginInfo>>,
    plugins_dialog: RefCell<Option<plugins::PluginsDialog>>,
    /// Ícone de bandeja (segundo plano).
    bg: Background,
    /// Mantém o processo vivo com a janela escondida; só `quit` o solta.
    _hold: gio::ApplicationHoldGuard,
    /// Último estado enviado à bandeja (para só avisar quando muda).
    bg_status: RefCell<String>,
    w: Widgets,
}

impl App {
    pub fn present(&self) {
        self.w.window.present();
    }

    /// Mostra a janela usando o token de ativação recebido de fora (bandeja). Usar o token
    /// encerra o cursor de "ocupado" que o GNOME mostra após o clique e, no Wayland, é o que
    /// permite trazer a janela para a frente.
    pub fn present_activated(&self, token: Option<&str>) {
        if let Some(t) = token {
            self.w.window.set_startup_id(t);
        }
        self.w.window.present();
    }

    /// Fechar a janela só a esconde (configuração `ui.background`, ligada por padrão).
    fn background_enabled(&self) -> bool {
        self.config
            .borrow()
            .as_ref()
            .is_none_or(|c| c.ui.background)
    }

    /// Início com a sessão (`--background`): só vale se o segundo plano estiver ligado, senão
    /// não haveria como trazer a janela de volta.
    pub fn can_start_hidden(&self) -> bool {
        self.background_enabled() && self.config.borrow().is_some()
    }

    /// Sair de verdade: desliga as chamadas e encerra o aplicativo.
    /// Sair pela bandeja. A bandeja do GNOME cria um token de ativação a cada clique no menu e
    /// mostra o cursor de "ocupado" até uma janela usá-lo (ou ~15 s depois); sair sem usá-lo
    /// deixa o cursor ocupado mesmo com o programa já fechado. Por isso a janela é ativada com
    /// o token antes de sair (se estava escondida, quase transparente). O mutter descarta
    /// o token entregue antes de a janela existir para ele (`maybe_activate`, mutter 50), e é
    /// isso que o `present()` de uma janela escondida faz: o token é entregue de novo depois
    /// que ela aparece.
    pub fn quit_activated(self: &Rc<Self>, token: Option<&str>) {
        let Some(t) = token else {
            self.quit();
            return;
        };
        let window = &self.w.window;
        let done = Rc::new(Cell::new(false));
        let finish = {
            let (app, done) = (self.clone(), done.clone());
            move || {
                if !done.replace(true) {
                    app.quit();
                }
            }
        };
        // Limite, caso a janela nunca apareça.
        glib::timeout_add_local_once(Duration::from_secs(3), finish.clone());
        let activate = {
            let (window, token, finish) = (window.clone(), t.to_string(), finish);
            move || {
                window.set_startup_id(&token);
                window.present();
                // Tempo de o compositor processar a ativação antes de o processo terminar.
                glib::timeout_add_local_once(Duration::from_millis(200), finish.clone());
            }
        };
        if window.is_visible() {
            activate();
            return;
        }
        // Quase invisível: com opacidade 0 o GTK não desenha nada, a janela não chega a aparecer
        // para o compositor e o token é descartado.
        window.set_opacity(0.01);
        let activate = RefCell::new(Some(activate));
        window.connect_map(move |_| {
            if let Some(activate) = activate.borrow_mut().take() {
                // Espera o primeiro quadro chegar ao compositor (aí a janela existe para ele).
                glib::timeout_add_local_once(Duration::from_millis(150), activate);
            }
        });
        window.present();
    }

    pub fn quit(&self) {
        let ids: Vec<CallId> = self.model.borrow().calls.iter().map(|c| c.id).collect();
        for id in ids {
            self.send(Command::Hangup(id));
        }
        self.finish_plugin_calls();
        self.app.quit();
    }

    /// Aplica `ui.autostart` (arquivo em ~/.config/autostart, em outra thread: é disco).
    fn apply_autostart(&self) {
        let Some(enabled) = self.config.borrow().as_ref().map(|c| c.ui.autostart) else {
            return;
        };
        let id = self.app.application_id().map(|s| s.to_string());
        std::thread::spawn(move || {
            if let Some(id) = id {
                if let Err(e) = background::set_autostart(&id, enabled) {
                    eprintln!("início com a sessão: {e}");
                }
            }
        });
    }

    pub fn new(
        application: &adw::Application,
        startup: Startup,
        path: Option<PathBuf>,
        opts: SessionOptions,
    ) -> Rc<App> {
        load_css();
        let w = build_widgets(application);
        let (tx, rx) = async_channel::unbounded::<(u64, BackendEvent)>();
        let (tray_tx, tray_rx) = async_channel::unbounded::<TrayEvent>();
        let bg = Background::start(
            application
                .application_id()
                .as_deref()
                .unwrap_or("io.github.pedrohmartini.SuperAloLinux"),
            tray_tx,
        );
        let (config, startup_error, first_run) = match startup {
            Startup::Ready(c) => (Some(*c), None, false),
            Startup::Missing => (None, None, true),
            Startup::Broken(msg) => (None, Some(msg), false),
        };

        let history_path = store::history_path();
        let history = history_path.as_deref().map(store::load).unwrap_or_default();
        let contacts_path = path.as_deref().and_then(contacts_path);
        let (contacts, contacts_error) = contacts::load(contacts_path.as_deref());
        let (plugin_tx, plugin_rx) = async_channel::unbounded::<PluginUpdate>();
        let plugins = PluginDirs::default_location().map(|dirs| {
            PluginHost::spawn(dirs, move |u| {
                let _ = plugin_tx.send_blocking(u);
            })
        });

        let app = Rc::new(App {
            app: application.clone(),
            path,
            opts,
            config: RefCell::new(config),
            startup_error: RefCell::new(startup_error),
            model: RefCell::new(CallModel::new()),
            backend: RefCell::new(None),
            generation: Cell::new(0),
            tx,
            audio_devices: RefCell::new(Vec::new()),
            settings: RefCell::new(None),
            dial_pending: Cell::new(false),
            syncing_levels: Cell::new(false),
            level_save_gen: Cell::new(0),
            offline: Cell::new(false),
            declined: Cell::new(None),
            history: RefCell::new(history),
            contacts: RefCell::new(contacts),
            history_path,
            contacts_path,
            contacts_error,
            plugins,
            call_feed: RefCell::new(CallFeed::default()),
            plugin_list: RefCell::new(Vec::new()),
            plugins_dialog: RefCell::new(None),
            bg,
            _hold: application.hold(),
            bg_status: RefCell::new(String::new()),
            w,
        });
        app.wire();
        app.apply_autostart();
        app.render_lists();
        if let Some(e) = &app.contacts_error {
            eprintln!("contatos: {e}");
        }
        app.start_backend();

        // Eventos do backend → thread principal do GTK.
        let weak = Rc::downgrade(&app);
        glib::spawn_future_local(async move {
            while let Ok((generation, ev)) = rx.recv().await {
                match weak.upgrade() {
                    Some(app) if app.generation.get() == generation => app.on_event(ev),
                    Some(_) => {} // evento de uma sessão antiga
                    None => break,
                }
            }
        });
        // Lista e erros dos plugins.
        let weak = Rc::downgrade(&app);
        glib::spawn_future_local(async move {
            while let Ok(update) = plugin_rx.recv().await {
                let Some(app) = weak.upgrade() else { break };
                app.on_plugin_update(update);
            }
        });
        // Pedidos do ícone da bandeja.
        let weak = Rc::downgrade(&app);
        glib::spawn_future_local(async move {
            while let Ok(ev) = tray_rx.recv().await {
                let Some(app) = weak.upgrade() else { break };
                match ev {
                    TrayEvent::Show(token) => app.present_activated(token.as_deref()),
                    TrayEvent::Quit(token) => app.quit_activated(token.as_deref()),
                }
            }
        });
        // Cronômetro da chamada.
        let weak = Rc::downgrade(&app);
        glib::timeout_add_seconds_local(1, move || match weak.upgrade() {
            Some(app) => {
                app.render_call_state();
                glib::ControlFlow::Continue
            }
            None => glib::ControlFlow::Break,
        });
        // Primeira execução: abre as configurações.
        if first_run {
            let weak = Rc::downgrade(&app);
            glib::idle_add_local_once(move || {
                if let Some(app) = weak.upgrade() {
                    app.open_settings();
                }
            });
        }
        app
    }

    /// Nome de exibição + ramal (ou só o ramal) para o indicador da conta.
    fn account_title(&self) -> String {
        let cfg = self.config.borrow();
        let Some(c) = cfg.as_ref() else {
            return String::new();
        };
        match c.account.display_name.as_deref().map(str::trim) {
            Some(n) if !n.is_empty() => format!("{n} • {}", c.account.username),
            _ => c.account.username.clone(),
        }
    }

    /// Aplica um ajuste de ganho/volume na hora e agenda a gravação no `config.toml`
    /// (depois de 1 s sem mexer, em outra thread: nada de disco na thread da interface).
    fn set_level(self: &Rc<Self>, which: Level, percent: u32) {
        {
            let mut cfg = self.config.borrow_mut();
            let Some(c) = cfg.as_mut() else { return };
            match which {
                Level::MicGain => c.audio.mic_gain = percent,
                Level::SpeakerVolume => c.audio.speaker_volume = percent,
            }
        }
        self.send(match which {
            Level::MicGain => Command::SetMicGain(percent),
            Level::SpeakerVolume => Command::SetSpeakerVolume(percent),
        });
        let gen = self.level_save_gen.get() + 1;
        self.level_save_gen.set(gen);
        let weak = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_secs(1), move || {
            let Some(app) = weak.upgrade() else { return };
            if app.level_save_gen.get() != gen {
                return; // ainda mexendo: a gravação fica para o último ajuste
            }
            let (Some(path), Some(cfg)) = (app.path.clone(), app.config.borrow().clone()) else {
                return;
            };
            std::thread::spawn(move || {
                let _ = cfg.save(&path);
            });
        });
    }

    fn toggle_connection(self: &Rc<Self>) {
        if self.config.borrow().is_none() || !self.model.borrow().calls.is_empty() {
            return;
        }
        self.offline.set(!self.offline.get());
        self.restart_backend();
    }

    fn username(&self) -> String {
        self.config
            .borrow()
            .as_ref()
            .map(|c| c.account.username.clone())
            .unwrap_or_default()
    }

    /// Inicia uma sessão nova com a configuração atual (ou mostra "não configurado").
    fn start_backend(&self) {
        let generation = self.generation.get() + 1;
        self.generation.set(generation);
        self.finish_plugin_calls(); // o modelo novo não conhece as chamadas antigas
        *self.model.borrow_mut() = CallModel::new();
        self.dial_pending.set(false);
        self.declined.set(None);
        match self.config.borrow().clone() {
            Some(_) if self.offline.get() => {
                self.model.borrow_mut().registration = Registration::Disconnected;
            }
            Some(cfg) => {
                let tx = self.tx.clone();
                *self.backend.borrow_mut() =
                    Some(Backend::spawn(cfg, self.opts.clone(), move |ev| {
                        let _ = tx.send_blocking((generation, ev));
                    }));
            }
            None => {
                self.model.borrow_mut().registration = match self.startup_error.borrow().clone() {
                    Some(msg) => Registration::StartFailed(msg),
                    None => Registration::NotConfigured,
                };
            }
        }
        self.render();
    }

    /// Encerra a sessão atual (em outra thread: o PJSIP demora a cancelar o registro) e
    /// inicia uma nova. O pjsua só admite uma sessão por vez, então espera a antiga terminar.
    fn restart_backend(self: &Rc<Self>) {
        let old = self.backend.borrow_mut().take();
        self.generation.set(self.generation.get() + 1); // descarta eventos da sessão antiga
        self.model.borrow_mut().registration = if self.offline.get() {
            Registration::Disconnected
        } else {
            Registration::Connecting
        };
        self.render();
        let (done_tx, done_rx) = async_channel::bounded::<()>(1);
        std::thread::spawn(move || {
            drop(old);
            let _ = done_tx.send_blocking(());
        });
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let _ = done_rx.recv().await;
            if let Some(app) = weak.upgrade() {
                app.start_backend();
            }
        });
    }

    fn send(&self, cmd: Command) {
        if let Some(b) = self.backend.borrow().as_ref() {
            b.send(cmd);
        }
    }

    /// A janela está na tela (nem escondida na bandeja, nem minimizada).
    fn window_in_view(&self) -> bool {
        let w = &self.w.window;
        w.is_visible() && !w.is_suspended()
    }

    /// Aviso informativo (chamada encerrada, recado novo...): com a janela na tela não mostra
    /// nada, para não cobrir os botões (o resultado já aparece nas listas); com ela escondida
    /// ou minimizada, vira notificação do sistema.
    fn notify_away(&self, id: &str, text: &str, button: Option<(&str, &str)>) {
        if self.window_in_view() {
            return;
        }
        let note = gio::Notification::new("Super AloLinux");
        note.set_body(Some(text));
        if let Some((label, action)) = button {
            note.add_button(label, action);
        }
        self.app.send_notification(Some(id), &note);
    }

    fn toast(&self, text: &str) {
        self.w.toasts.add_toast(adw::Toast::new(text));
    }

    // ---------------------------------------------------------------- ações

    fn dial(&self) {
        let target = self.w.entry.text().trim().to_string();
        // Digitou um nome: preenche o número sugerido; o segundo Enter liga.
        let completion = self.contacts.borrow().completion(&target);
        if let Some(number) = completion {
            self.fill_dial(&number);
            return;
        }
        if target.is_empty() || self.dial_pending.get() || !self.model.borrow().can_dial() {
            return;
        }
        self.dial_pending.set(true);
        self.send(Command::Call(target));
    }

    fn render_dial_hint(&self) {
        let text = dial_hint_text(&self.w.entry.text(), self.config.borrow().as_ref());
        self.w.dial_hint.set_visible(text.is_some());
        self.w.dial_hint.set_label(text.as_deref().unwrap_or(""));
    }

    fn hangup(&self) {
        let id = self.model.borrow().current().map(|c| c.id);
        if let Some(id) = id {
            self.send(Command::Hangup(id));
        }
    }

    /// Chamada recebida que "atender"/"recusar" devem tratar: a em foco, se estiver tocando;
    /// senão a que chegou durante a conversa.
    fn ringing_id(&self) -> Option<CallId> {
        let m = self.model.borrow();
        m.current()
            .filter(|c| c.is_ringing_incoming())
            .or_else(|| m.waiting())
            .map(|c| c.id)
    }

    /// Coloca em espera a chamada em conversa (se houver) antes de atender/discar outra.
    fn hold_current(&self) {
        let id = self
            .model
            .borrow()
            .current()
            .filter(|c| c.is_connected())
            .map(|c| c.id);
        if let Some(id) = id {
            self.send(Command::Hold(id));
        }
    }

    fn answer(&self) {
        if let Some(id) = self.ringing_id() {
            self.hold_current();
            self.send(Command::Answer(id));
        }
    }

    fn decline(&self) {
        if let Some(id) = self.ringing_id() {
            self.declined.set(Some(id));
            self.send(Command::Reject(id));
        }
    }

    fn hold(&self) {
        self.hold_current();
    }

    /// Retoma uma chamada em espera; a que estava em conversa vai para espera (troca).
    fn resume(&self, id: CallId) {
        self.hold_current();
        self.send(Command::Resume(id));
    }

    // ------------------------------------------------------------- histórico

    fn record_history(&self, n: &Notice, declined: bool) {
        let when = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let Some(entry) = HistoryEntry::from_notice(n, declined, when) else {
            return;
        };
        if entry.number.is_empty() {
            return;
        }
        self.history.borrow_mut().push(entry);
        self.save_history();
        self.render_lists();
    }

    // Arquivos pequenos (uns poucos KB): gravar na thread da interface leva microssegundos.
    fn save_history(&self) {
        if let Some(p) = &self.history_path {
            if let Err(e) = store::save(p, &*self.history.borrow()) {
                self.toast(&format!("Não foi possível gravar o histórico: {e}"));
            }
        }
    }

    fn clear_history(&self) {
        self.history.borrow_mut().clear();
        self.save_history();
        self.render_lists();
    }

    /// Liga para um número vindo das listas.
    /// Link `tel:`/`sip:` recebido do desktop: traz a janela e deixa o destino no campo,
    /// pronto para confirmar com Enter/Ligar.
    pub fn prefill_target(&self, target: &str) {
        self.w.window.present();
        if !self.model.borrow().calls.is_empty() {
            self.toast(&format!("Em chamada. Destino recebido: {target}"));
            return;
        }
        self.fill_dial(target);
    }

    /// Coloca um destino no campo de discagem, com o cursor no fim, sem ligar, e mostra a
    /// aba Discar (o pedido pode vir de outra aba, como Recentes).
    fn fill_dial(&self, target: &str) {
        self.w.views.set_visible_child_name("keypad");
        self.w.entry.set_text(target);
        self.w.entry.set_position(-1);
        self.w.entry.grab_focus_without_selecting();
    }

    fn dial_number(&self, number: &str) {
        if self.dial_pending.get() || !self.model.borrow().can_dial() {
            self.toast("Não é possível ligar agora");
            return;
        }
        self.w.entry.set_text(number);
        self.dial_pending.set(true);
        self.send(Command::Call(number.to_string()));
    }

    fn render_lists(&self) {
        let w = &self.w;
        let contacts = self.contacts.borrow();
        clear_list(&w.recents_list);
        for e in &self.history.borrow().entries {
            let when = glib::DateTime::from_unix_local(e.when as i64)
                .ok()
                .and_then(|d| d.format("%d/%m %H:%M").ok())
                .map(|s| s.to_string())
                .unwrap_or_default();
            let mut sub = format!("{} • {when}", e.label());
            if e.duration_secs > 0 {
                sub += &format!(
                    " • {}",
                    alolinux_core::format_duration(std::time::Duration::from_secs(e.duration_secs))
                );
            }
            // O nome é resolvido na hora: renomear o contato atualiza o histórico.
            let contact = contacts.find_by_number(&e.number);
            let name = contact.map_or(e.peer.as_str(), |c| c.name.as_str());
            let row = list_row(name, &format!("{sub} • {}", e.number));
            let fav = contact.is_some_and(|c| c.favorite);
            if contact.is_none() {
                row.add_suffix(&action_button(
                    "contact-new-symbolic",
                    "Salvar contato",
                    "app.save-contact",
                    &e.number,
                ));
            }
            row.add_suffix(&action_button(
                if fav {
                    "starred-symbolic"
                } else {
                    "non-starred-symbolic"
                },
                if fav {
                    "Remover dos favoritos"
                } else {
                    "Adicionar aos favoritos"
                },
                "app.toggle-favorite",
                &e.number,
            ));
            // Não liga direto: leva o número à aba Discar para conferir antes.
            row.add_suffix(&action_button(
                "call-start-symbolic",
                "Discar este número",
                "app.fill-number",
                &e.number,
            ));
            w.recents_list.append(&row);
        }
        w.clear_history_button
            .set_sensitive(!self.history.borrow().entries.is_empty());

        drop(contacts);
        self.render_suggestions();
        self.render_favorites();
        self.render_contacts();
    }

    /// Nome do outro lado de uma chamada, preferindo o do contato.
    fn call_name(&self, c: &CallInfo) -> String {
        self.contacts.borrow().display_name(&c.number, &c.peer)
    }

    fn hangup_call(&self, id: CallId) {
        self.send(Command::Hangup(id));
    }

    /// Nova chamada com a atual em espera (consulta, antes de uma transferência assistida).
    fn dial_second(&self, target: &str) {
        let target = target.trim();
        if target.is_empty() || self.dial_pending.get() || !self.model.borrow().can_add_call() {
            return;
        }
        self.dial_pending.set(true);
        self.hold_current();
        self.send(Command::Call(target.to_string()));
    }

    fn add_call_dialog(self: &Rc<Self>) {
        if !self.model.borrow().can_add_call() {
            return;
        }
        let entry = number_entry();
        let dialog = adw::AlertDialog::new(
            Some("Nova chamada"),
            Some("A chamada atual ficará em espera."),
        );
        dialog.add_responses(&[("cancel", "Cancelar"), ("call", "Ligar")]);
        dialog.set_response_appearance("call", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("call"));
        dialog.set_close_response("cancel");
        dialog.set_extra_child(Some(&entry));
        let focus_entry = entry.clone();
        let weak = Rc::downgrade(self);
        dialog.connect_response(None, move |_, response| {
            if let (Some(a), "call") = (weak.upgrade(), response) {
                a.dial_second(&entry.text());
            }
        });
        dialog.present(Some(&self.w.window));
        glib::idle_add_local_once(move || {
            focus_entry.grab_focus();
        });
    }

    fn transfer_dialog(self: &Rc<Self>) {
        let (cur, held) = {
            let m = self.model.borrow();
            let cur = m.current().filter(|c| c.is_connected()).map(|c| c.id);
            let held = m.held().next().map(|c| (c.id, self.call_name(c)));
            (cur, held)
        };
        let Some(cur) = cur else { return };
        let entry = number_entry();
        let dialog = adw::AlertDialog::new(
            Some("Transferir chamada"),
            Some("Digite o destino para transferir agora (cega)."),
        );
        dialog.add_responses(&[("cancel", "Cancelar"), ("blind", "Transferir")]);
        if let Some((_, peer)) = &held {
            dialog.set_body(&format!(
                "Digite o destino para transferir agora (cega), ou transfira esta chamada para {peer}, que está em espera (assistida)."
            ));
            dialog.add_response("attended", &format!("Para {peer}"));
        }
        dialog.set_response_appearance("blind", adw::ResponseAppearance::Suggested);
        dialog.set_default_response(Some("blind"));
        dialog.set_close_response("cancel");
        dialog.set_extra_child(Some(&entry));
        let focus_entry = entry.clone();
        let weak = Rc::downgrade(self);
        dialog.connect_response(None, move |_, response| {
            let Some(a) = weak.upgrade() else { return };
            match (response, &held) {
                ("blind", _) => {
                    let target = entry.text().trim().to_string();
                    if target.is_empty() {
                        a.toast("Informe o destino da transferência");
                    } else {
                        a.send(Command::Transfer(cur, target));
                    }
                }
                // A chamada em espera é transferida para quem estamos falando agora.
                ("attended", Some((held_id, _))) => {
                    a.send(Command::TransferAttended(*held_id, cur))
                }
                _ => {}
            }
        });
        dialog.present(Some(&self.w.window));
        glib::idle_add_local_once(move || {
            focus_entry.grab_focus();
        });
    }

    fn toggle_mute(&self, muted: bool) {
        self.model.borrow_mut().set_muted(muted);
        self.send(Command::SetMuted(muted));
    }

    /// Começa ou para a gravação da chamada em conversa.
    fn toggle_recording(&self) {
        let (id, number, recording) = {
            let m = self.model.borrow();
            let Some(c) = m.current().filter(|c| c.is_connected()) else {
                return;
            };
            (c.id, c.number.clone(), m.is_recording(c.id))
        };
        if recording {
            self.send(Command::StopRecording(id));
            return;
        }
        let when = glib::DateTime::now_local()
            .and_then(|d| d.format("%Y-%m-%d_%H-%M-%S"))
            .map(|s| s.to_string())
            .unwrap_or_default();
        self.send(Command::StartRecording {
            call_id: id,
            dir: recordings_dir(),
            name: alolinux_core::recording::file_stem(&when, &number),
        });
    }

    /// Abre a pasta das gravações no gerenciador de arquivos (criando-a, se preciso).
    fn open_recordings(self: &Rc<Self>) {
        let dir = recordings_dir();
        let (tx, rx) = async_channel::bounded(1);
        {
            let dir = dir.clone();
            std::thread::spawn(move || {
                use std::os::unix::fs::DirBuilderExt;
                let made = std::fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(&dir);
                let _ = tx.send_blocking(made);
            });
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Ok(made) = rx.recv().await else { return };
            let Some(app) = weak.upgrade() else { return };
            let fail = |e: String| format!("Não foi possível abrir {}: {e}", dir.display());
            if let Err(e) = made {
                app.toast(&fail(e.to_string()));
                return;
            }
            let launcher = gtk::FileLauncher::new(Some(&gio::File::for_path(&dir)));
            if let Err(e) = launcher.launch_future(Some(&app.w.window)).await {
                app.toast(&fail(e.to_string()));
            }
        });
    }

    /// Tecla digitada na tela de chamada: aperta o botão correspondente do teclado DTMF.
    /// Retorna `false` se a tecla não é para a chamada (e segue o caminho normal).
    fn type_dtmf(&self, key: char) -> bool {
        let Some(index) = keypad_index(key) else {
            return false;
        };
        let in_call = self.w.stack.visible_child_name().as_deref() == Some("call")
            && self.w.window.visible_dialog().is_none()
            && self
                .model
                .borrow()
                .current()
                .is_some_and(|c| c.can_send_dtmf());
        // Num campo de texto, a tecla é texto.
        let typing =
            gtk::prelude::GtkWindowExt::focus(&self.w.window).is_some_and(|f| f.is::<gtk::Text>());
        if !in_call || typing {
            return false;
        }
        // Abre o teclado, para se ver o que foi digitado.
        self.w.keypad_button.set_active(true);
        let (column, row) = ((index % 3) as i32, (index / 3) as i32);
        if let Some(button) = self.w.keypad.child_at(column, row) {
            button.set_state_flags(gtk::StateFlags::ACTIVE, false);
            glib::timeout_add_local_once(Duration::from_millis(150), move || {
                button.unset_state_flags(gtk::StateFlags::ACTIVE);
            });
        }
        self.press_digit(key);
        true
    }

    fn press_digit(&self, digit: char) {
        let call_id = self
            .model
            .borrow()
            .current()
            .filter(|c| c.can_send_dtmf())
            .map(|c| c.id);
        match call_id {
            Some(id) => self.send(Command::Dtmf(id, digit.to_string())),
            None => {
                let e = &self.w.entry;
                let mut pos = e.position();
                e.insert_text(&digit.to_string(), &mut pos);
                e.set_position(pos);
            }
        }
    }

    // ----------------------------------------------------------- configurações

    /// Texto sobre onde a senha está (para o diálogo). Não consulta o chaveiro: a chamada
    /// pode travar, e esta função roda na thread da interface.
    fn password_note(&self) -> String {
        let in_file = self
            .config
            .borrow()
            .as_ref()
            .and_then(|c| c.account.password.clone())
            .is_some_and(|p| !p.is_empty());
        if in_file {
            "A senha está no config.toml. Digite uma nova para guardá-la no chaveiro do sistema."
        } else {
            "A senha fica no chaveiro do sistema. Deixe em branco para manter a atual."
        }
        .into()
    }

    fn open_settings(self: &Rc<Self>) {
        if let Some(h) = self.settings.borrow().as_ref() {
            h.present(&self.w.window);
            return;
        }
        let initial = self
            .config
            .borrow()
            .clone()
            .unwrap_or_else(|| Config::new("", ""));
        let devices = self.audio_devices.borrow().clone();
        let weak = Rc::downgrade(self);
        let weak_mic = Rc::downgrade(self);
        let handle = settings::open(
            initial,
            &devices,
            &self.password_note(),
            move |saved| match weak.upgrade() {
                Some(app) => app.save_settings(saved),
                None => Err("o aplicativo está encerrando".into()),
            },
            move |preview| {
                let Some(app) = weak_mic.upgrade() else {
                    return;
                };
                let (cmd, starting, what) = match preview {
                    Preview::MicGain(p) => (Command::SetMicGain(p), false, ""),
                    Preview::RingVolume(p) => (Command::SetRingtoneVolume(p), false, ""),
                    Preview::MicTest(req) => {
                        (Command::MicTest(req.clone()), req.is_some(), "o microfone")
                    }
                    Preview::RingTest(on) => (Command::RingTest(on), on, "o toque"),
                };
                let refuse = if !starting {
                    None
                } else if app.backend.borrow().is_none() {
                    Some(format!("Conecte-se ao servidor para testar {what}"))
                } else if !app.model.borrow().calls.is_empty() {
                    Some("Termine a chamada antes de testar".to_string())
                } else {
                    None
                };
                match refuse {
                    Some(msg) => {
                        app.toast(&msg);
                        if let Some(h) = app.settings.borrow().as_ref() {
                            h.reset_mic_test();
                            h.reset_ring_test();
                        }
                    }
                    None => app.send(cmd),
                }
            },
        );
        let weak = Rc::downgrade(self);
        handle.on_closed(move || {
            if let Some(app) = weak.upgrade() {
                app.settings.borrow_mut().take();
                // Os testes não sobrevivem à janela.
                app.send(Command::MicTest(None));
                app.send(Command::RingTest(false));
                // Cancelar: ganho e volume do toque voltam ao salvo (se salvou, a sessão
                // reinicia com o novo).
                let saved = app
                    .config
                    .borrow()
                    .as_ref()
                    .map(|c| (c.audio.mic_gain, c.audio.ringtone_volume));
                if let Some((gain, ring)) = saved {
                    app.send(Command::SetMicGain(gain));
                    app.send(Command::SetRingtoneVolume(ring));
                }
            }
        });
        handle.present(&self.w.window);
        *self.settings.borrow_mut() = Some(handle);

        // Sem sessão ativa (primeira execução ou falha ao iniciar), ninguém enviará a lista
        // de dispositivos: enumera em outra thread (leva cerca de 1 s).
        let no_session = self.backend.borrow().is_none()
            || matches!(
                self.model.borrow().registration,
                Registration::StartFailed(_)
            );
        if devices.is_empty() && no_session {
            let (tx, rx) = async_channel::bounded(1);
            std::thread::spawn(move || {
                let _ = tx.send_blocking(enumerate_audio_devices().ok());
            });
            let weak = Rc::downgrade(self);
            glib::spawn_future_local(async move {
                if let (Ok(Some(list)), Some(app)) = (rx.recv().await, weak.upgrade()) {
                    *app.audio_devices.borrow_mut() = list.clone();
                    if let Some(h) = app.settings.borrow().as_ref() {
                        h.set_devices(&list);
                    }
                }
            });
        }
    }

    /// Valida o que dá na hora, guarda a senha no chaveiro EM OUTRA THREAD (com limite de
    /// tempo), grava o `config.toml` e reinicia a sessão SIP. O resultado vem por avisos.
    fn save_settings(self: &Rc<Self>, saved: SavedSettings) -> Result<String, String> {
        if !self.model.borrow().calls.is_empty() {
            return Err("Termine a chamada antes de salvar.".into());
        }
        let path = self
            .path
            .clone()
            .ok_or("Não foi possível determinar onde gravar o config.toml.")?;
        let SavedSettings {
            config: cfg,
            password,
        } = saved;
        let previous = self
            .config
            .borrow()
            .as_ref()
            .and_then(|c| c.account.password.clone());

        // 1) chaveiro, fora da thread da interface
        let (tx, rx) = async_channel::bounded::<Result<(), String>>(1);
        match &password {
            Some(pw) => {
                let (key, pw) = (secret_key(&cfg), pw.clone());
                std::thread::spawn(move || {
                    let _ = tx.send_blocking(SystemKeyring::new().set(&key, &pw));
                });
            }
            None => drop(tx),
        }

        // 2) quando o chaveiro responde (ou vence o limite de 10 s), grava o arquivo
        let weak = Rc::downgrade(self);
        let done = Rc::new(Cell::new(false));
        let finish: Rc<FinishSave> = {
            let (done, cfg, password) = (done.clone(), cfg.clone(), password.clone());
            Rc::new(move |keyring| {
                if done.replace(true) {
                    return;
                }
                let Some(app) = weak.upgrade() else { return };
                match settings_store(
                    cfg.clone(),
                    password.clone(),
                    keyring,
                    previous.clone(),
                    &path,
                ) {
                    Ok((saved_cfg, note)) => {
                        *app.config.borrow_mut() = Some(saved_cfg);
                        *app.startup_error.borrow_mut() = None;
                        app.apply_autostart();
                        app.render_dial_hint();
                        app.toast(&note);
                        app.offline.set(false);
                        app.restart_backend();
                    }
                    Err(e) => app.toast(&format!("Não foi possível salvar: {e}")),
                }
            })
        };
        if password.is_some() {
            let f = finish.clone();
            glib::spawn_future_local(async move {
                if let Ok(r) = rx.recv().await {
                    f(Some(r));
                }
            });
            let f = finish.clone();
            glib::timeout_add_seconds_local_once(10, move || f(None));
        } else {
            finish(None);
        }
        Ok("Salvando…".into())
    }

    fn show_about(&self) {
        let about = adw::AboutDialog::builder()
            .application_name("Super AloLinux")
            .application_icon("io.github.pedrohmartini.SuperAloLinux")
            .developer_name("Pedro Martini")
            .version(env!("CARGO_PKG_VERSION"))
            .comments("Softphone SIP para FreePBX")
            .website("https://github.com/pedrohmartini/super-alolinux")
            .license_type(gtk::License::Gpl20)
            .build();
        about.present(Some(&self.w.window));
    }

    // --------------------------------------------------------------- eventos

    fn on_event(self: &Rc<Self>, ev: BackendEvent) {
        if let BackendEvent::CallLevels { mic, speaker } = &ev {
            self.w.mic_meter.set(*mic);
            self.w.volume_meter.set(*speaker);
            return;
        }
        if let BackendEvent::MicLevel(level) = &ev {
            if let Some(h) = self.settings.borrow().as_ref() {
                h.set_mic_level(*level);
            }
            return;
        }
        if let BackendEvent::AudioDevices(list) = &ev {
            *self.audio_devices.borrow_mut() = list.clone();
            if let Some(h) = self.settings.borrow().as_ref() {
                h.set_devices(list);
            }
            return;
        }
        if matches!(ev, BackendEvent::CallPlaced { .. } | BackendEvent::Error(_)) {
            self.dial_pending.set(false);
        }
        if matches!(ev, BackendEvent::Error(_)) {
            if let Some(h) = self.settings.borrow().as_ref() {
                h.reset_mic_test();
            }
        }
        let was_registered = self.model.borrow().registration == Registration::Registered;
        let notices = self.model.borrow_mut().apply(&ev, Instant::now());
        let now_registered = self.model.borrow().registration == Registration::Registered;
        if now_registered && !was_registered {
            self.sync_watch();
        }
        if matches!(ev, BackendEvent::Sip(alolinux_core::Event::Buddy { .. })) {
            self.render_lists();
        }
        self.feed_plugins(&notices, self.declined.get());
        for n in notices {
            match n {
                Notice::IncomingCall { call_id, from }
                | Notice::IncomingWhileBusy { call_id, from } => {
                    let from = self
                        .model
                        .borrow()
                        .calls
                        .iter()
                        .find(|c| c.id == call_id)
                        .map_or(from, |c| self.call_name(c));
                    let note = gio::Notification::new("Chamada recebida");
                    note.set_body(Some(&from));
                    note.set_priority(gio::NotificationPriority::Urgent);
                    note.add_button("Atender", "app.answer");
                    note.add_button("Recusar", "app.decline");
                    self.app.send_notification(Some(NOTIFICATION_ID), &note);
                    self.w.window.present();
                }
                Notice::CallEnded { call_id, .. } => {
                    self.app.withdraw_notification(NOTIFICATION_ID);
                    self.app.withdraw_notification("background-call");
                    let declined = self.declined.take() == Some(call_id);
                    // O aviso usa o nome do contato; o histórico guarda o que o PBX enviou.
                    let mut shown = n.clone();
                    if let Notice::CallEnded { peer, number, .. } = &mut shown {
                        *peer = self.contacts.borrow().display_name(number, peer);
                    }
                    if let Some(mut text) = call_ended_text(&shown, declined) {
                        let quality = self
                            .model
                            .borrow()
                            .last_ended_quality(call_id)
                            .and_then(|q| q.summary())
                            .and_then(|s| s.ended_text());
                        if let Some(quality) = quality {
                            text = format!("{text} • {quality}");
                        }
                        self.notify_away("call-ended", &text, None);
                    }
                    self.record_history(&n, declined);
                }
                Notice::TransferDone { .. } => {
                    self.notify_away("transfer", "Chamada transferida", None)
                }
                Notice::NewVoicemail { new } => self.notify_away(
                    "voicemail",
                    &format!(
                        "Novo recado na caixa postal ({new} {})",
                        if new == 1 { "nova" } else { "novas" }
                    ),
                    None,
                ),
                Notice::RecordingSaved(path) => {
                    eprintln!("gravação salva em {}", path.display());
                    self.notify_away(
                        "recording",
                        "Gravação salva",
                        Some(("Abrir pasta", "app.open-recordings")),
                    );
                }
                // Erros (ex.: transferência recusada) continuam aparecendo na janela.
                Notice::Error(msg) => {
                    if self.window_in_view() {
                        self.toast(&msg);
                    } else {
                        self.notify_away("error", &msg, None);
                    }
                }
            }
        }
        self.render();
    }

    // ---------------------------------------------------------- renderização

    /// Coloca nos controles deslizantes da chamada os valores da configuração.
    fn sync_levels(&self) {
        let Some((mic, vol)) = self
            .config
            .borrow()
            .as_ref()
            .map(|c| (c.audio.mic_gain, c.audio.speaker_volume))
        else {
            return;
        };
        self.syncing_levels.set(true);
        self.w.mic_scale.set_value(mic.min(200) as f64);
        self.w.volume_scale.set_value(vol.min(200) as f64);
        self.syncing_levels.set(false);
    }

    fn render(&self) {
        let m = self.model.borrow();
        let w = &self.w;

        let reg = registration_text(&m.registration, &self.username());
        let class = match m.registration {
            Registration::Registered => "status-ok",
            Registration::Connecting | Registration::Reconnecting { .. } => "status-wait",
            Registration::Disconnected => "status-off",
            _ => "status-bad",
        };
        for label in [&w.reg_label, &w.reg_label_call, &w.account_dot] {
            for c in ["status-ok", "status-bad", "status-wait", "status-off"] {
                label.remove_css_class(c);
            }
            label.add_css_class(class);
        }
        w.reg_label.set_text(&reg);
        w.reg_label_call.set_text(&reg);
        let bg_status = if m.calls.is_empty() {
            reg.clone()
        } else {
            "Em chamada".to_string()
        };
        if *self.bg_status.borrow() != bg_status {
            self.bg.set_status(&bg_status);
            *self.bg_status.borrow_mut() = bg_status;
        }
        // Na página de discagem, "Registrado" já aparece como a bolinha verde.
        let has_account = self.config.borrow().is_some();
        w.reg_label
            .set_visible(!(has_account && m.registration == Registration::Registered));
        w.reg_label_call
            .set_visible(!(has_account && m.registration == Registration::Registered));
        w.account_button.set_visible(has_account);
        let title = self.account_title();
        w.account_name.set_text(&title);
        w.connect_button.set_label(if self.offline.get() {
            "Conectar"
        } else {
            "Desconectar"
        });
        w.connect_button.set_sensitive(m.calls.is_empty());

        let cur = m.current().cloned();
        let waiting = m.waiting().cloned();
        let held: Vec<CallInfo> = m.held().cloned().collect();
        let paused: Vec<CallId> = held
            .iter()
            .map(|c| c.id)
            .filter(|id| m.is_recording(*id))
            .collect();
        let (can_add, muted, no_calls) = (m.can_add_call(), m.muted, m.calls.is_empty());
        let can_dial = m.can_dial();
        let recording = cur.as_ref().is_some_and(|c| m.is_recording(c.id));
        let registered = m.registration == Registration::Registered;
        let new_voicemails = m.mwi.new;
        drop(m);

        w.voicemail_button.set_visible(new_voicemails > 0);
        w.voicemail_button.set_label(&format!(
            "Caixa postal • {new_voicemails} {}",
            if new_voicemails == 1 { "nova" } else { "novas" }
        ));

        if no_calls {
            self.w.mic_meter.reset();
            self.w.volume_meter.reset();
            // Voltando de uma chamada: já deixa o campo pronto para digitar.
            if w.stack.visible_child_name().as_deref() != Some("dial") {
                w.entry.grab_focus_without_selecting();
            }
            w.stack.set_visible_child_name("dial");
            let can = can_dial && !self.dial_pending.get();
            w.dial_button
                .set_sensitive(can && !w.entry.text().trim().is_empty());
            let was_sensitive = w.entry.is_sensitive();
            w.entry.set_sensitive(can || registered);
            // O campo só habilita depois do registro: nesse momento, pega o foco.
            if !was_sensitive
                && w.entry.is_sensitive()
                && w.window.is_active()
                && self.settings.borrow().is_none()
            {
                w.entry.grab_focus_without_selecting();
            }
            w.mute_button.set_active(false);
            w.keypad_button.set_active(false);
            return;
        }

        if w.stack.visible_child_name().as_deref() != Some("call") {
            self.sync_levels();
        }
        w.stack.set_visible_child_name("call");
        match &cur {
            Some(c) => {
                let name = self.call_name(c);
                w.avatar.set_text(Some(&name));
                w.peer.set_text(if name.is_empty() { "…" } else { &name });
                let ringing = c.is_ringing_incoming();
                let connected = c.is_connected();
                w.incoming_controls.set_visible(ringing);
                w.in_call_controls.set_visible(!ringing);
                w.levels.set_visible(!ringing);
                let keypad = c.can_send_dtmf();
                w.keypad_button.set_sensitive(keypad);
                w.mute_button.set_sensitive(connected);
                w.hold_button.set_sensitive(connected);
                w.record_button.set_sensitive(connected);
                if recording {
                    w.record_button.add_css_class("recording");
                    w.record_button.set_tooltip_text(Some("Parar a gravação"));
                } else {
                    w.record_button.remove_css_class("recording");
                    w.record_button.set_tooltip_text(Some("Gravar a chamada"));
                }
                w.transfer_button.set_sensitive(connected);
                w.add_button
                    .set_sensitive(can_add && !self.dial_pending.get());
                if w.mute_button.is_active() != muted {
                    w.mute_button.set_active(muted);
                }
                if !keypad {
                    w.keypad_button.set_active(false);
                }
                w.keypad.set_visible(w.keypad_button.is_active());
            }
            None => {
                // Só há chamadas em espera: nada em conversa.
                w.avatar.set_text(None);
                w.peer.set_text("Em espera");
                w.incoming_controls.set_visible(false);
                w.in_call_controls.set_visible(false);
                w.levels.set_visible(false);
                w.keypad.set_visible(false);
                w.keypad_button.set_active(false);
            }
        }

        // Chamada tocando durante a conversa.
        w.waiting_box.set_visible(waiting.is_some());
        if let Some(c) = &waiting {
            w.waiting_label
                .set_text(&format!("Chamada em espera: {}", self.call_name(c)));
            // Os botões da tela principal tratam a chamada em foco; aqui só há o "atender".
        }

        // Chamadas que colocamos em espera.
        while let Some(child) = w.held_box.first_child() {
            w.held_box.remove(&child);
        }
        w.held_box.set_visible(!held.is_empty());
        for c in &held {
            let row = gtk::Box::builder().spacing(8).build();
            let label = gtk::Label::builder()
                .label(format!(
                    "{} • em espera{}",
                    self.call_name(c),
                    if paused.contains(&c.id) {
                        " • gravação pausada"
                    } else {
                        ""
                    }
                ))
                .hexpand(true)
                .xalign(0.0)
                .ellipsize(gtk::pango::EllipsizeMode::End)
                .build();
            let resume = gtk::Button::builder()
                .icon_name("media-playback-start-symbolic")
                .tooltip_text("Retomar")
                .action_name("app.resume")
                .action_target(&c.id.to_variant())
                .build();
            let hang = gtk::Button::builder()
                .icon_name("call-stop-symbolic")
                .tooltip_text("Desligar")
                .action_name("app.hangup-call")
                .action_target(&c.id.to_variant())
                .build();
            for b in [&resume, &hang] {
                b.add_css_class("flat");
            }
            row.append(&label);
            row.append(&resume);
            row.append(&hang);
            w.held_box.append(&row);
        }
        self.render_call_state();
    }

    fn render_call_state(&self) {
        self.render_quality();
        let m = self.model.borrow();
        if let Some(c) = m.current() {
            let mut text = call_state_text(c, Instant::now());
            if m.is_recording(c.id) {
                text.push_str(" • Gravando");
            }
            self.w.state.set_text(&text);
        } else if !m.calls.is_empty() {
            self.w.state.set_text("Retome uma chamada abaixo");
        }
    }

    // ------------------------------------------------------------------ ligações

    fn wire(self: &Rc<Self>) {
        let w = &self.w;

        let weak = Rc::downgrade(self);
        w.quality_button.connect_clicked(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(a) = weak.upgrade() {
                    a.show_current_quality();
                }
            }
        ));
        w.dial_button.connect_clicked(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(a) = weak.upgrade() {
                    a.dial();
                }
            }
        ));
        w.entry.connect_activate(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(a) = weak.upgrade() {
                    a.dial();
                }
            }
        ));
        w.entry.connect_changed(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(a) = weak.upgrade() {
                    a.render_suggestions();
                    a.render_dial_hint();
                    a.render();
                }
            }
        ));
        w.mute_button.connect_toggled(glib::clone!(
            #[strong]
            weak,
            move |b| {
                if let Some(a) = weak.upgrade() {
                    if b.is_active() != a.model.borrow().muted {
                        a.toggle_mute(b.is_active());
                    }
                }
            }
        ));
        w.keypad_button.connect_toggled(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(a) = weak.upgrade() {
                    a.w.keypad.set_visible(a.w.keypad_button.is_active());
                }
            }
        ));

        w.hold_button.connect_clicked(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(a) = weak.upgrade() {
                    a.hold();
                }
            }
        ));
        w.record_button.connect_clicked(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(a) = weak.upgrade() {
                    a.toggle_recording();
                }
            }
        ));
        w.add_button.connect_clicked(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(a) = weak.upgrade() {
                    a.add_call_dialog();
                }
            }
        ));
        w.transfer_button.connect_clicked(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(a) = weak.upgrade() {
                    a.transfer_dialog();
                }
            }
        ));

        for (name, f) in [
            (
                "call-number",
                (|a: &Rc<App>, n: &str| a.dial_number(n)) as fn(&Rc<App>, &str),
            ),
            ("toggle-favorite", App::toggle_favorite),
            ("toggle-contact-favorite", App::toggle_contact_favorite),
            ("edit-contact", App::edit_contact),
            ("save-contact", App::save_number_dialog),
            (
                "fill-number",
                (|a: &Rc<App>, n: &str| a.fill_dial(n)) as fn(&Rc<App>, &str),
            ),
        ] {
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, param| {
                if let (Some(a), Some(n)) = (weak.upgrade(), param.and_then(|p| p.get::<String>()))
                {
                    f(&a, &n);
                }
            });
            self.app.add_action(&action);
        }
        w.new_contact_button.connect_clicked(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(a) = weak.upgrade() {
                    a.new_contact();
                }
            }
        ));
        let weak_search = Rc::downgrade(self);
        w.contacts_search.connect_search_changed(move |_| {
            if let Some(a) = weak_search.upgrade() {
                a.render_contacts();
            }
        });
        w.clear_history_button.connect_clicked(glib::clone!(
            #[strong]
            weak,
            move |_| {
                if let Some(a) = weak.upgrade() {
                    a.clear_history();
                }
            }
        ));

        // Ações com o id da chamada (linhas da lista de espera).
        for (name, f) in [
            ("resume", App::resume as fn(&App, CallId)),
            ("hangup-call", App::hangup_call),
        ] {
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::INT32));
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, param| {
                if let (Some(a), Some(id)) = (weak.upgrade(), param.and_then(|p| p.get::<CallId>()))
                {
                    f(&a, id);
                }
            });
            self.app.add_action(&action);
        }

        // Teclado físico durante a chamada. Na fase de captura, para valer com o foco em
        // qualquer botão da tela.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let shortcut = modifiers.intersects(
                gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::ALT_MASK,
            );
            match (weak.upgrade(), key.to_unicode()) {
                (Some(a), Some(c)) if !shortcut && a.type_dtmf(c) => glib::Propagation::Stop,
                _ => glib::Propagation::Proceed,
            }
        });
        w.window.add_controller(keys);

        for grid in [&w.dial_keypad, &w.keypad] {
            let weak = Rc::downgrade(self);
            fill_keypad(grid, move |d| {
                if let Some(a) = weak.upgrade() {
                    a.press_digit(d);
                }
            });
        }

        // Ganho do microfone e volume do fone: valem na hora e ficam salvos no config.toml.
        let weak = Rc::downgrade(self);
        w.mic_scale.connect_value_changed(move |sc| {
            if let Some(a) = weak.upgrade() {
                if !a.syncing_levels.get() {
                    a.set_level(Level::MicGain, sc.value().round() as u32);
                }
            }
        });
        let weak = Rc::downgrade(self);
        w.volume_scale.connect_value_changed(move |sc| {
            if let Some(a) = weak.upgrade() {
                if !a.syncing_levels.get() {
                    a.set_level(Level::SpeakerVolume, sc.value().round() as u32);
                }
            }
        });

        // Ações usadas pelos botões da tela e da notificação do desktop.
        for (name, f) in [
            ("answer", App::answer as fn(&App)),
            ("decline", App::decline),
            ("hangup", App::hangup),
        ] {
            let action = gio::SimpleAction::new(name, None);
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, _| {
                if let Some(a) = weak.upgrade() {
                    f(&a);
                    a.w.window.present();
                }
            });
            self.app.add_action(&action);
        }

        for (name, f) in [
            ("settings", App::open_settings as fn(&Rc<App>)),
            ("toggle-connection", App::toggle_connection),
            ("plugins", |a: &Rc<App>| a.open_plugins()),
            ("open-recordings", App::open_recordings),
            ("event-log", App::open_event_log),
            ("about", |a: &Rc<App>| a.show_about()),
        ] {
            let action = gio::SimpleAction::new(name, None);
            let weak = Rc::downgrade(self);
            action.connect_activate(move |_, _| {
                if let Some(a) = weak.upgrade() {
                    f(&a);
                }
            });
            self.app.add_action(&action);
        }
        self.app
            .set_accels_for_action("app.settings", &["<Control>comma"]);

        // Ao abrir/voltar para a janela, o foco já vai para o campo de discagem.
        let weak = Rc::downgrade(self);
        w.window.connect_is_active_notify(move |win| {
            if let Some(a) = weak.upgrade() {
                if win.is_active()
                    && a.w.stack.visible_child_name().as_deref() == Some("dial")
                    && a.w.entry.is_sensitive()
                    && a.settings.borrow().is_none()
                {
                    a.w.entry.grab_focus_without_selecting();
                }
            }
        });

        // Fecha a janela: com o segundo plano ligado só esconde (o registro e as chamadas
        // continuam); senão encerra de vez, desligando a chamada ativa.
        let weak = Rc::downgrade(self);
        w.window.connect_close_request(move |_| {
            let Some(a) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if !a.background_enabled() {
                a.quit();
                return glib::Propagation::Proceed;
            }
            a.w.window.set_visible(false);
            if !a.model.borrow().calls.is_empty() {
                let note = gio::Notification::new("Chamada em andamento");
                note.set_body(Some(
                    "O Super AloLinux continua em segundo plano. Use o ícone da bandeja ou abra o aplicativo para voltar.",
                ));
                a.app.send_notification(Some("background-call"), &note);
            }
            glib::Propagation::Stop
        });

        let action = gio::SimpleAction::new("quit", None);
        let weak = Rc::downgrade(self);
        action.connect_activate(move |_, _| {
            if let Some(a) = weak.upgrade() {
                a.quit();
            }
        });
        self.app.add_action(&action);
        self.app.set_accels_for_action("app.quit", &["<Control>q"]);
    }
}

fn load_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(include_str!("style.css"));
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}

fn clear_list(list: &gtk::ListBox) {
    while let Some(child) = list.first_child() {
        list.remove(&child);
    }
}

fn list_row(title: &str, subtitle: &str) -> adw::ActionRow {
    adw::ActionRow::builder()
        .title(glib::markup_escape_text(title))
        .subtitle(glib::markup_escape_text(subtitle))
        .build()
}

/// Botão redondo que dispara uma ação `app.*` com um texto como parâmetro.
fn action_button(icon: &str, tip: &str, action: &str, target: &str) -> gtk::Button {
    let b = gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tip)
        .action_name(action)
        .action_target(&target.to_variant())
        .valign(gtk::Align::Center)
        .build();
    b.add_css_class("flat");
    b.add_css_class("circular");
    b
}

/// Página rolável com uma lista de cartões e, se houver, uma barra de ação no topo.
fn list_page(top: Option<&gtk::Widget>, list: &gtk::ListBox, empty: &str) -> gtk::Box {
    list.add_css_class("boxed-list");
    list.set_selection_mode(gtk::SelectionMode::None);
    let placeholder = gtk::Label::builder()
        .label(empty)
        .wrap(true)
        .justify(gtk::Justification::Center)
        .margin_top(32)
        .margin_bottom(32)
        .build();
    placeholder.add_css_class("dim-label");
    list.set_placeholder(Some(&placeholder));
    let inner = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    if let Some(top) = top {
        inner.append(top);
    }
    inner.append(list);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&inner)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    page.append(&scroll);
    page
}

fn number_entry() -> gtk::Entry {
    let entry = gtk::Entry::builder()
        .placeholder_text("Número ou ramal")
        .input_purpose(gtk::InputPurpose::Phone)
        .activates_default(true)
        .build();
    gtk::prelude::EditableExt::set_alignment(&entry, 0.5);
    clean_pasted_numbers(&entry);
    entry
}

/// Ao colar um telefone formatado (`(11) 3000-0000`, `Tel: +55 16 …`), o campo fica só com os
/// dígitos. Texto que não parece telefone (nome de contato, `sip:`) entra como veio.
fn clean_pasted_numbers(entry: &gtk::Entry) {
    let Some(text) = entry.delegate() else { return };
    text.connect_insert_text(|editable, inserted, pos| {
        // Um caractere por vez é digitação; colar (ou arrastar) insere vários de uma vez.
        if inserted.chars().nth(1).is_none() {
            return;
        }
        if let Some(clean) = dialing::clean_pasted(inserted).filter(|c| c != inserted) {
            editable.stop_signal_emission_by_name("insert-text");
            editable.insert_text(&clean, pos);
        }
    });
}

/// Texto da dica abaixo do campo de discagem: só quando o prefixo muda o número.
/// (Ex.: `Será discado: 0 1130000000`.)
fn dial_hint_text(target: &str, cfg: Option<&Config>) -> Option<String> {
    let cfg = cfg?;
    let plan = cfg.dial.plan();
    if plan.outside_prefix.is_empty() || target.trim().is_empty() {
        return None;
    }
    let clean = dialing::clean_target(target);
    let out = dialing::outgoing_target(&clean, plan);
    let rest = out.strip_prefix(plan.outside_prefix)?;
    (out != clean).then(|| format!("Será discado: {} {rest}", plan.outside_prefix))
}

/// Posição da tecla no teclado do programa (`None` se ele não a tem).
fn keypad_index(key: char) -> Option<usize> {
    KEYS.iter().position(|k| k.chars().eq([key]))
}

fn new_keypad_grid() -> gtk::Grid {
    gtk::Grid::builder()
        .row_spacing(10)
        .column_spacing(10)
        .halign(gtk::Align::Center)
        .build()
}

fn fill_keypad(grid: &gtk::Grid, on_digit: impl Fn(char) + Clone + 'static) {
    for (i, key) in KEYS.iter().enumerate() {
        let b = gtk::Button::with_label(key);
        b.add_css_class("keypad-button");
        b.add_css_class("circular");
        let digit = key.chars().next().unwrap();
        let on_digit = on_digit.clone();
        b.connect_clicked(move |_| on_digit(digit));
        grid.attach(&b, (i % 3) as i32, (i / 3) as i32, 1, 1);
    }
}

/// Linha "ícone + controle deslizante (0–200 %)" da tela de chamada.
fn level_row(icon: &str, tip: &str, meter: &Meter) -> (gtk::Box, gtk::Scale) {
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 200.0, 5.0);
    scale.set_value(100.0);
    scale.set_hexpand(true);
    scale.set_draw_value(true);
    scale.set_value_pos(gtk::PositionType::Right);
    scale.set_format_value_func(|_, v| format!("{v:.0}%"));
    scale.add_mark(100.0, gtk::PositionType::Bottom, None);
    scale.set_tooltip_text(Some(tip));
    let row = gtk::Box::builder().spacing(10).width_request(330).build();
    row.append(&gtk::Image::from_icon_name(icon));
    row.append(&scale);
    row.append(&meter.root);
    (row, scale)
}

fn build_widgets(application: &adw::Application) -> Widgets {
    let reg_label = gtk::Label::builder()
        .wrap(true)
        .justify(gtk::Justification::Center)
        .build();
    let reg_label_call = gtk::Label::builder()
        .wrap(true)
        .justify(gtk::Justification::Center)
        .build();

    // --- página de discagem
    let entry = gtk::Entry::builder()
        .placeholder_text("Número ou ramal")
        .input_purpose(gtk::InputPurpose::Phone)
        .halign(gtk::Align::Fill)
        .build();
    entry.add_css_class("dial-entry");
    gtk::prelude::EditableExt::set_alignment(&entry, 0.5);
    clean_pasted_numbers(&entry);
    let dial_hint = gtk::Label::builder().visible(false).build();
    dial_hint.add_css_class("dim-label");
    dial_hint.add_css_class("caption");
    let dial_button = gtk::Button::builder()
        .icon_name("call-start-symbolic")
        .halign(gtk::Align::Center)
        .tooltip_text("Ligar")
        .build();
    dial_button.add_css_class("suggested-action");
    dial_button.add_css_class("pill");
    dial_button.set_width_request(160);

    let dial_page = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(14)
        .margin_top(12)
        .margin_bottom(24)
        .margin_start(24)
        .margin_end(24)
        .build();
    let voicemail_button = gtk::Button::builder()
        .halign(gtk::Align::Center)
        .visible(false)
        .action_name("app.call-number")
        .action_target(&VOICEMAIL_NUMBER.to_variant())
        .build();
    voicemail_button.add_css_class("suggested-action");
    voicemail_button.add_css_class("pill");
    let account_dot = gtk::Label::new(Some("●"));
    let account_name = gtk::Label::new(None);
    account_name.add_css_class("heading");
    let account_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    account_row.append(&account_dot);
    account_row.append(&account_name);
    account_row.append(&gtk::Image::from_icon_name("pan-down-symbolic"));
    let connect_button = gtk::Button::builder()
        .action_name("app.toggle-connection")
        .build();
    connect_button.add_css_class("flat");
    let account_popover = gtk::Popover::new();
    account_popover.set_child(Some(&connect_button));
    {
        let pop = account_popover.clone();
        connect_button.connect_clicked(move |_| pop.popdown());
    }
    let account_button = gtk::MenuButton::builder()
        .child(&account_row)
        .popover(&account_popover)
        .halign(gtk::Align::Start)
        .direction(gtk::ArrowType::Up)
        .visible(false)
        .tooltip_text("Conexão com o servidor")
        .build();
    account_button.add_css_class("flat");
    account_button.set_margin_start(6);
    account_button.set_margin_top(2);
    account_button.set_margin_bottom(2);
    // As sugestões ocupam a sobra de espaço acima do campo e rolam se faltar: assim o campo
    // e o teclado não saem do lugar enquanto se digita.
    let suggestions = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .valign(gtk::Align::End)
        .margin_bottom(4) // espaço para a sombra do cartão dentro da área rolável
        .margin_start(2)
        .margin_end(2)
        .visible(false)
        .build();
    suggestions.add_css_class("boxed-list");
    let suggestions_area = gtk::ScrolledWindow::builder()
        .child(&suggestions)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    dial_page.append(&suggestions_area);
    dial_page.append(&reg_label);
    dial_page.append(&voicemail_button);
    dial_page.append(&entry);
    dial_page.append(&dial_hint);
    let dial_keypad = new_keypad_grid();
    dial_page.append(&dial_keypad);
    dial_page.append(&dial_button);

    let recents_list = gtk::ListBox::new();
    let favorites_list = gtk::ListBox::new();
    let clear_history_button = gtk::Button::with_label("Limpar histórico");
    clear_history_button.add_css_class("flat");
    clear_history_button.set_halign(gtk::Align::End);
    let contacts_list = gtk::ListBox::new();
    let contacts_search = gtk::SearchEntry::builder()
        .placeholder_text("Buscar")
        .hexpand(true)
        .build();
    let new_contact_button = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("Novo contato")
        .build();
    let contacts_bar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    contacts_bar.append(&contacts_search);
    contacts_bar.append(&new_contact_button);
    let views = adw::ViewStack::new();
    views.add_titled_with_icon(
        &dial_page,
        Some("keypad"),
        "Discar",
        "input-dialpad-symbolic",
    );
    views.add_titled_with_icon(
        &list_page(
            Some(clear_history_button.upcast_ref()),
            &recents_list,
            "Nenhuma chamada ainda",
        ),
        Some("recents"),
        "Recentes",
        "document-open-recent-symbolic",
    );
    views.add_titled_with_icon(
        &list_page(
            None,
            &favorites_list,
            "Nenhum favorito ainda.\nMarque a estrela de um contato.",
        ),
        Some("favorites"),
        "Favoritos",
        "starred-symbolic",
    );
    views.add_titled_with_icon(
        &list_page(
            Some(contacts_bar.upcast_ref()),
            &contacts_list,
            "Nenhum contato",
        ),
        Some("contacts"),
        "Contatos",
        "avatar-default-symbolic",
    );
    views.set_vexpand(true);
    let switcher = adw::ViewSwitcherBar::new();
    switcher.set_stack(Some(&views));
    switcher.set_reveal(true);
    let main_page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    main_page.append(&views);
    main_page.append(&switcher);

    // --- página de chamada
    let avatar = adw::Avatar::new(112, None, true);
    let peer = gtk::Label::builder().build();
    peer.add_css_class("call-peer");
    let state = gtk::Label::builder().build();
    state.add_css_class("call-state");
    // Fica na barra de título (só durante a conversa): na tela não desloca nenhum botão.
    let quality_button = gtk::Button::builder()
        .visible(false)
        .icon_name("network-cellular-signal-good-symbolic")
        .build();
    quality_button.add_css_class("flat");

    let mute_button = gtk::ToggleButton::builder()
        .icon_name("microphone-disabled-symbolic")
        .tooltip_text("Silenciar microfone")
        .build();
    mute_button.add_css_class("circular");
    mute_button.add_css_class("keypad-button");
    mute_button.add_css_class("toggle-active");
    let keypad_button = gtk::ToggleButton::builder()
        .icon_name("input-dialpad-symbolic")
        .tooltip_text("Teclado (DTMF)")
        .build();
    keypad_button.add_css_class("circular");
    keypad_button.add_css_class("keypad-button");
    keypad_button.add_css_class("toggle-active");
    let round = |icon: &str, tip: &str| {
        let b = gtk::Button::builder()
            .icon_name(icon)
            .tooltip_text(tip)
            .build();
        b.add_css_class("circular");
        b.add_css_class("keypad-button");
        b
    };
    let hold_button = round("media-playback-pause-symbolic", "Colocar em espera");
    let add_button = round("list-add-symbolic", "Nova chamada");
    let transfer_button = round("go-next-symbolic", "Transferir");
    let record_button = gtk::Button::builder()
        .label("REC")
        .tooltip_text("Gravar a chamada")
        .build();
    record_button.add_css_class("circular");
    record_button.add_css_class("keypad-button");
    record_button.add_css_class("record-button");
    let hangup_button = gtk::Button::builder()
        .icon_name("call-stop-symbolic")
        .tooltip_text("Desligar")
        .action_name("app.hangup")
        .build();
    hangup_button.add_css_class("hangup-button");
    hangup_button.add_css_class("circular");
    hangup_button.add_css_class("keypad-button");

    let in_call_controls = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(14)
        .halign(gtk::Align::Center)
        .build();
    let row1 = gtk::Box::builder()
        .spacing(14)
        .halign(gtk::Align::Center)
        .build();
    row1.append(&mute_button);
    row1.append(&hold_button);
    row1.append(&keypad_button);
    row1.append(&record_button);
    let row2 = gtk::Box::builder()
        .spacing(14)
        .halign(gtk::Align::Center)
        .build();
    row2.append(&add_button);
    row2.append(&hangup_button);
    row2.append(&transfer_button);
    in_call_controls.append(&row1);
    in_call_controls.append(&row2);
    let mic_meter = Meter::new("O que você fala (com o ganho)");
    let volume_meter = Meter::new("O que você ouve (com o volume)");
    let (mic_row, mic_scale) = level_row(
        "audio-input-microphone-symbolic",
        "Ganho do microfone",
        &mic_meter,
    );
    let (volume_row, volume_scale) =
        level_row("audio-headphones-symbolic", "Volume do fone", &volume_meter);
    let levels = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .halign(gtk::Align::Center)
        .margin_top(6)
        .build();
    levels.append(&mic_row);
    levels.append(&volume_row);

    // Chamada tocando durante a conversa.
    let waiting_label = gtk::Label::builder().hexpand(true).xalign(0.0).build();
    let waiting_answer = gtk::Button::builder()
        .icon_name("call-start-symbolic")
        .tooltip_text("Atender (a atual fica em espera)")
        .action_name("app.answer")
        .build();
    waiting_answer.add_css_class("answer-button");
    waiting_answer.add_css_class("circular");
    let waiting_decline = gtk::Button::builder()
        .icon_name("call-stop-symbolic")
        .tooltip_text("Recusar")
        .action_name("app.decline")
        .build();
    waiting_decline.add_css_class("hangup-button");
    waiting_decline.add_css_class("circular");
    let waiting_box = gtk::Box::builder().spacing(8).visible(false).build();
    waiting_box.add_css_class("card");
    waiting_box.append(&waiting_label);
    waiting_box.append(&waiting_decline);
    waiting_box.append(&waiting_answer);
    let held_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(4)
        .visible(false)
        .build();

    let answer_button = gtk::Button::builder()
        .icon_name("call-start-symbolic")
        .tooltip_text("Atender")
        .action_name("app.answer")
        .build();
    answer_button.add_css_class("circular");
    answer_button.add_css_class("keypad-button");
    answer_button.add_css_class("answer-button");
    let decline_button = gtk::Button::builder()
        .icon_name("call-stop-symbolic")
        .tooltip_text("Recusar")
        .action_name("app.decline")
        .build();
    decline_button.add_css_class("hangup-button");
    decline_button.add_css_class("circular");
    decline_button.add_css_class("keypad-button");
    let incoming_controls = gtk::Box::builder()
        .spacing(48)
        .halign(gtk::Align::Center)
        .build();
    incoming_controls.append(&decline_button);
    incoming_controls.append(&answer_button);

    let call_keypad = new_keypad_grid();
    call_keypad.set_visible(false);
    let call_page = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(14)
        .margin_top(24)
        .margin_bottom(24)
        .margin_start(24)
        .margin_end(24)
        .valign(gtk::Align::Center)
        .build();
    call_page.append(&avatar);
    call_page.append(&peer);
    call_page.append(&state);
    call_page.append(&incoming_controls);
    call_page.append(&in_call_controls);
    call_page.append(&call_keypad);
    call_page.append(&levels);
    call_page.append(&waiting_box);
    call_page.append(&held_box);
    call_page.append(&reg_label_call);

    let stack = gtk::Stack::builder()
        .transition_type(gtk::StackTransitionType::Crossfade)
        .build();
    stack.add_named(&main_page, Some("dial"));
    stack.add_named(&call_page, Some("call"));

    let header = adw::HeaderBar::new();
    // Título com o ícone do programa à esquerda do nome.
    let title = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    title.append(
        &gtk::Image::builder()
            .icon_name(crate::APP_ID)
            .pixel_size(20)
            .accessible_role(gtk::AccessibleRole::Presentation)
            .build(),
    );
    title.append(
        &gtk::Label::builder()
            .label("Super AloLinux")
            .css_classes(["title"])
            .ellipsize(gtk::pango::EllipsizeMode::End)
            .build(),
    );
    header.set_title_widget(Some(&title));
    let menu = gio::Menu::new();
    menu.append(Some("Configurações"), Some("app.settings"));
    menu.append(Some("Plugins"), Some("app.plugins"));
    menu.append(
        Some("Abrir pasta de gravações"),
        Some("app.open-recordings"),
    );
    menu.append(Some("Registro de eventos"), Some("app.event-log"));
    menu.append(Some("Sobre"), Some("app.about"));
    menu.append(Some("Sair"), Some("app.quit"));
    let menu_button = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .menu_model(&menu)
        .tooltip_text("Menu")
        .build();
    header.pack_end(&menu_button);
    header.pack_start(&quality_button);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&stack));
    // Rodapé fixo: a conta aparece no mesmo lugar nas duas telas.
    toolbar.add_bottom_bar(&account_button);
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&toolbar));

    let window = adw::ApplicationWindow::builder()
        .application(application)
        .title("Super AloLinux")
        .default_width(400)
        .default_height(780)
        .content(&toasts)
        .build();

    Widgets {
        window,
        toasts,
        stack,
        reg_label,
        account_button,
        account_dot,
        account_name,
        connect_button,
        entry,
        dial_button,
        suggestions,
        dial_hint,
        voicemail_button,
        avatar,
        peer,
        state,
        quality_button,
        reg_label_call,
        in_call_controls,
        levels,
        mic_meter,
        volume_meter,
        mic_scale,
        volume_scale,
        incoming_controls,
        mute_button,
        keypad_button,
        record_button,
        hold_button,
        add_button,
        transfer_button,
        views,
        recents_list,
        favorites_list,
        contacts_list,
        contacts_search,
        new_contact_button,
        clear_history_button,
        waiting_box,
        waiting_label,
        held_box,
        keypad: call_keypad,
        dial_keypad,
    }
}

#[cfg(test)]
mod tests {
    use super::{clean_pasted_numbers, dial_hint_text, number_entry};
    use alolinux_core::Config;
    use gtk::prelude::*;

    /// Colar = inserir vários caracteres de uma vez no `GtkText` do campo. Precisa de um
    /// display (X ou Wayland); sem ele o teste não tem como rodar e só avisa.
    #[test]
    fn pasting_a_formatted_phone_keeps_only_the_digits() {
        if gtk::init().is_err() {
            eprintln!("sem display: teste da colagem pulado");
            return;
        }
        let entry = number_entry();
        let paste = |text: &str| {
            entry.set_text("");
            let editable = entry.delegate().unwrap();
            let mut pos = 0;
            editable.insert_text(text, &mut pos);
            entry.text().to_string()
        };
        assert_eq!(paste("(11) 3000-0000"), "1130000000");
        assert_eq!(paste("Tel: +55 11 3000-0000"), "+551130000000");
        assert_eq!(paste("Maria Souza"), "Maria Souza");
        assert_eq!(paste("sip:2001@pbx"), "sip:2001@pbx");
        // Colar no meio do que já foi digitado.
        entry.set_text("0");
        let mut pos = 1;
        entry
            .delegate()
            .unwrap()
            .insert_text("11 3000-0000", &mut pos);
        assert_eq!(entry.text(), "01130000000");
        // O campo principal usa a mesma ligação.
        let main = gtk::Entry::new();
        clean_pasted_numbers(&main);
        main.delegate()
            .unwrap()
            .insert_text("(11) 3000-0000", &mut 0);
        assert_eq!(main.text(), "1130000000");
    }

    #[test]
    fn dial_hint_only_when_prefix_changes_the_number() {
        let mut cfg = Config::new("pbx", "1153");
        assert_eq!(dial_hint_text("(11) 3000-0000", Some(&cfg)), None);
        cfg.dial.outside_prefix = "0".into();
        assert_eq!(
            dial_hint_text("(11) 3000-0000", Some(&cfg)).as_deref(),
            Some("Será discado: 0 1130000000")
        );
        assert_eq!(
            dial_hint_text("+551130000000", Some(&cfg)).as_deref(),
            Some("Será discado: 0 1130000000")
        );
        assert_eq!(dial_hint_text("1002", Some(&cfg)), None);
        assert_eq!(dial_hint_text("01130000000", Some(&cfg)), None);
        assert_eq!(dial_hint_text("Maria", Some(&cfg)), None);
        assert_eq!(dial_hint_text("", Some(&cfg)), None);
        assert_eq!(dial_hint_text("30000000", None), None);
    }
}
