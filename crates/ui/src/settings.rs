//! Diálogo de configurações (conta, áudio, codecs, rede). Só monta widgets e converte de/para
//! `Config`; salvar e reiniciar a sessão é feito pelo `App` (callback `on_save`).

use adw::prelude::*;
use alolinux_core::config::{EchoCanceller, Srtp, Transport};
use alolinux_core::{
    pipewire_output_volume, AudioDevice, Config, OutputVolume, PIPEWIRE_NODE_PREFIX,
};
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const ECHO_LABELS: [&str; 4] = [
    "WebRTC AEC3 (recomendado)",
    "WebRTC (antigo)",
    "Speex",
    "Desligado",
];
const ECHO_VALUES: [EchoCanceller; 4] = [
    EchoCanceller::Webrtc3,
    EchoCanceller::Webrtc,
    EchoCanceller::Speex,
    EchoCanceller::Off,
];
/// Quais opções o algoritmo de eco aceita: (supressão de ruído, ganho automático).
fn echo_features(ec: EchoCanceller) -> (bool, bool) {
    match ec {
        EchoCanceller::Webrtc3 => (true, true),
        EchoCanceller::Webrtc => (true, false),
        _ => (false, false),
    }
}
/// Duração do eco: padrão do PJSIP (`PJSUA_DEFAULT_EC_TAIL_LEN`) e limites da tela. Desligar
/// o cancelador é pelo combo "Cancelamento de eco", não por 0 aqui.
const DEFAULT_ECHO_TAIL_MS: u32 = 200;
const MIN_ECHO_TAIL_MS: u32 = 50;
const MAX_ECHO_TAIL_MS: u32 = 800;

/// Valor do `echo_tail_ms` a gravar: o padrão continua vazio no `config.toml` se já estava
/// vazio (segue o padrão do PJSIP); qualquer outro valor é gravado.
fn echo_tail_to_config(value: u32, previous: Option<u32>) -> Option<u32> {
    if value == DEFAULT_ECHO_TAIL_MS && previous.is_none() {
        None
    } else {
        Some(value)
    }
}
/// (nome do codec no PJSIP, rótulo)
const CODECS: [(&str, &str); 4] = [
    ("opus", "Opus"),
    ("G722", "G.722 (banda larga)"),
    ("PCMA", "G.711 A-law"),
    ("PCMU", "G.711 µ-law"),
];
const SYSTEM_DEFAULT: &str = "Padrão do sistema";
const SAME_AS_CALL: &str = "Mesmo da chamada";

/// Ajustes que valem na hora, antes de salvar (Cancelar volta ao que estava salvo).
pub enum Preview {
    /// Teste do microfone: `Some(dispositivo)` começa, `None` termina.
    MicTest(Option<Option<String>>),
    /// Ganho do microfone em %.
    MicGain(u32),
    /// Teste do toque: `true` toca, `false` para.
    RingTest(bool),
    /// Volume do toque em %.
    RingVolume(u32),
}

/// O que o usuário confirmou no diálogo.
pub struct SavedSettings {
    pub config: Config,
    /// Senha digitada (vazia = manter a atual).
    pub password: Option<String>,
}

struct Rows {
    server: adw::EntryRow,
    username: adw::EntryRow,
    password: adw::PasswordEntryRow,
    display_name: adw::EntryRow,
    transport: adw::ComboRow,
    srtp: adw::ComboRow,
    dial_prefix: adw::EntryRow,
    extension_digits: adw::SpinRow,
    capture: adw::ComboRow,
    playback: adw::ComboRow,
    hw_warning: adw::ActionRow,
    echo: adw::ComboRow,
    echo_tail: adw::SpinRow,
    noise: adw::SwitchRow,
    gain: adw::SwitchRow,
    ringtone: adw::SwitchRow,
    ring_volume: gtk::Scale,
    ring_volume_row: adw::ActionRow,
    ring_test: gtk::ToggleButton,
    ring_device: adw::ComboRow,
    ring_low_volume: adw::ActionRow,
    show_all: adw::SwitchRow,
    mic_test: gtk::ToggleButton,
    mic_bar: gtk::LevelBar,
    mic_row: adw::ActionRow,
    mic_gain: gtk::Scale,
    mic_gain_row: adw::ActionRow,
    codecs: Vec<(&'static str, adw::SwitchRow)>,
    port: adw::SpinRow,
    keepalive: adw::SpinRow,
    tls_verify: adw::SwitchRow,
    tls_ca: adw::EntryRow,
    stun: adw::EntryRow,
    ice: adw::SwitchRow,
    background: adw::SwitchRow,
    autostart: adw::SwitchRow,
}

struct Inner {
    dialog: adw::Window,
    toasts: adw::ToastOverlay,
    rows: Rows,
    initial: Config,
    /// Nomes de dispositivo por posição do combo (`None` = padrão do sistema).
    capture_names: RefCell<Vec<Option<String>>>,
    playback_names: RefCell<Vec<Option<String>>>,
    ring_names: RefCell<Vec<Option<String>>>,
    /// Última lista de dispositivos recebida (para refazer os combos ao alternar o filtro).
    devices: RefCell<Vec<AudioDevice>>,
    /// Conta as consultas de volume do toque: só vale a resposta da última.
    ring_volume_check: Cell<u64>,
}

/// Referência ao diálogo aberto (barata de clonar).
#[derive(Clone)]
pub struct SettingsHandle {
    inner: Rc<Inner>,
}

impl SettingsHandle {
    pub fn present(&self, parent: &impl IsA<gtk::Window>) {
        self.inner.dialog.set_transient_for(Some(parent));
        self.inner.dialog.present();
    }

    /// Atualiza as listas de dispositivos mantendo o que estava escolhido.
    pub fn set_devices(&self, devices: &[AudioDevice]) {
        *self.inner.devices.borrow_mut() = devices.to_vec();
        refill(&self.inner);
    }

    /// Nível do microfone (0.0 a 1.0); cai devagar para a barra não tremer.
    pub fn set_mic_level(&self, level: f32) {
        let bar = &self.inner.rows.mic_bar;
        if self.inner.rows.mic_test.is_active() {
            bar.set_value((level as f64).max(bar.value() * 0.8));
        }
    }

    /// Desliga o botão "Testar" (o backend não pôde/parou de medir).
    pub fn reset_mic_test(&self) {
        self.inner.rows.mic_test.set_active(false);
    }

    /// Desliga o botão "Testar" do toque.
    pub fn reset_ring_test(&self) {
        self.inner.rows.ring_test.set_active(false);
    }

    pub fn on_closed(&self, f: impl Fn() + 'static) {
        self.inner.dialog.connect_close_request(move |_| {
            f();
            glib::Propagation::Proceed
        });
    }
}

/// Refaz os três combos de dispositivo a partir da lista guardada, mantendo as escolhas.
fn refill(i: &Inner) {
    let show_all = i.rows.show_all.is_active();
    let devices = i.devices.borrow();
    let cap = selected_name(&i.rows.capture, &i.capture_names.borrow());
    let play = selected_name(&i.rows.playback, &i.playback_names.borrow());
    let ring = selected_name(&i.rows.ring_device, &i.ring_names.borrow());
    fill_devices(
        &i.rows.capture,
        &i.capture_names,
        &devices,
        true,
        cap.as_deref(),
        SYSTEM_DEFAULT,
        show_all,
    );
    fill_devices(
        &i.rows.playback,
        &i.playback_names,
        &devices,
        false,
        play.as_deref(),
        SYSTEM_DEFAULT,
        show_all,
    );
    fill_devices(
        &i.rows.ring_device,
        &i.ring_names,
        &devices,
        false,
        ring.as_deref(),
        SAME_AS_CALL,
        show_all,
    );
    update_hw_warning(i);
}

/// Barra de nível com as cores de volume: azul (baixo), amarelo (médio), vermelho (alto).
pub fn level_bar(width: i32, tip: &str) -> gtk::LevelBar {
    let bar = gtk::LevelBar::builder()
        .min_value(0.0)
        .max_value(1.0)
        .valign(gtk::Align::Center)
        .width_request(width)
        .tooltip_text(tip)
        .build();
    bar.add_css_class("meter");
    // Cada limite vale até o seu valor e o nome vira a classe CSS da barra nessa faixa.
    // Os limites padrão (low/high/full) saem para não misturar com as cores do tema.
    for name in ["low", "high", "full"] {
        bar.remove_offset_value(Some(name));
    }
    bar.add_offset_value("meter-blue", 0.6);
    bar.add_offset_value("meter-yellow", 0.85);
    bar.add_offset_value("meter-red", 1.0);
    bar
}

/// Faz o combo mostrar os textos por inteiro (o padrão do libadwaita corta com "..."):
/// tanto o valor escolhido na linha quanto os itens da lista que abre.
fn show_full_text(row: &adw::ComboRow) {
    let text_of = |obj: &glib::Object| {
        obj.downcast_ref::<gtk::StringObject>()
            .map(|s| s.string().to_string())
            .unwrap_or_default()
    };

    // Valor escolhido, na própria linha.
    let shown = gtk::SignalListItemFactory::new();
    shown.connect_setup(|_, item| {
        let label = gtk::Label::builder().xalign(1.0).build();
        item.downcast_ref::<gtk::ListItem>()
            .unwrap()
            .set_child(Some(&label));
    });
    shown.connect_bind(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
        if let (Some(obj), Some(label)) = (item.item(), item.child().and_downcast::<gtk::Label>()) {
            label.set_text(&text_of(&obj));
        }
    });
    row.set_factory(Some(&shown));

    // Itens da lista, com o visto no escolhido.
    let list = gtk::SignalListItemFactory::new();
    list.connect_setup(|_, item| {
        let b = gtk::Box::builder().spacing(12).build();
        let label = gtk::Label::builder().xalign(0.0).hexpand(true).build();
        let check = gtk::Image::from_icon_name("object-select-symbolic");
        b.append(&label);
        b.append(&check);
        item.downcast_ref::<gtk::ListItem>()
            .unwrap()
            .set_child(Some(&b));
    });
    let weak_row = row.downgrade();
    list.connect_bind(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
        let Some(obj) = item.item() else { return };
        let Some(b) = item.child().and_downcast::<gtk::Box>() else {
            return;
        };
        let label = b.first_child().and_downcast::<gtk::Label>().unwrap();
        let check = b.last_child().unwrap();
        label.set_text(&text_of(&obj));
        let mark = {
            let (check, obj) = (check.clone(), obj.clone());
            move |row: &adw::ComboRow| {
                check.set_opacity(if row.selected_item().as_ref() == Some(&obj) {
                    1.0
                } else {
                    0.0
                });
            }
        };
        if let Some(row) = weak_row.upgrade() {
            mark(&row);
            let id = row.connect_selected_item_notify(mark);
            // Guardado no item para desligar no `unbind` (os itens são reaproveitados).
            // SAFETY: a chave só guarda este tipo, e só este código a lê.
            unsafe { item.set_data("selected-handler", id) };
        }
    });
    let weak_row = row.downgrade();
    list.connect_unbind(move |_, item| {
        let item = item.downcast_ref::<gtk::ListItem>().unwrap();
        // SAFETY: mesma chave e mesmo tipo de `connect_bind`.
        let id = unsafe { item.steal_data::<glib::SignalHandlerId>("selected-handler") };
        if let (Some(id), Some(row)) = (id, weak_row.upgrade()) {
            row.disconnect(id);
        }
    });
    row.set_list_factory(Some(&list));
}

fn selected_name(row: &adw::ComboRow, names: &[Option<String>]) -> Option<String> {
    names.get(row.selected() as usize).cloned().flatten()
}

fn is_direct_hardware(name: &str) -> bool {
    name.starts_with("hw:") || name.starts_with("plughw:")
}

fn device_label(name: &str) -> String {
    match name {
        n if is_direct_hardware(n) => format!("{n} (hardware direto)"),
        n => n.to_string(),
    }
}

/// Dispositivos que cabem numa lista curta. Com PipeWire, só os aparelhos dele (alto-falante,
/// fone...): os nomes do ALSA ficam para "Mostrar todos os dispositivos". Sem PipeWire, os
/// servidores de som (`pipewire`, `pulse`, `default`) e as placas (`plughw:`); o resto do ALSA
/// (hw, dmix, hdmi, surround, front...) também só em "Mostrar todos".
fn is_common_device(name: &str, has_pipewire: bool) -> bool {
    if has_pipewire {
        return name.starts_with(PIPEWIRE_NODE_PREFIX);
    }
    matches!(name, "pipewire" | "pulse" | "default") || name.starts_with("plughw:")
}

/// Dispositivos "filtro" que os plugins do ALSA (`libasound2-plugins`) instalam: conversores de
/// taxa e de canais, o processamento do Speex, JACK, OSS, codificador A52... Não servem para
/// telefonia (o `speex` ainda dobraria o processamento com o nosso cancelamento de eco) e
/// confundem com os algoritmos de mesmo nome, por isso nunca aparecem, nem em "Mostrar todos".
fn is_alsa_plugin_filter(name: &str) -> bool {
    const FILTERS: &[&str] = &[
        "lavrate",
        "samplerate",
        "speexrate",
        "jack",
        "oss",
        "speex",
        "upmix",
        "vdownmix",
        "a52",
        "arcam_av",
    ];
    let base = name.split(':').next().unwrap_or(name);
    FILTERS.contains(&base) || base == "usbstream"
}

/// Rótulo de um dispositivo que estava escolhido e não existe agora (ex.: fone USB desligado).
fn missing_device_label(name: &str) -> String {
    match name.strip_prefix(PIPEWIRE_NODE_PREFIX) {
        Some(node) => format!("{node} (desconectado)"),
        None => format!("{name} (indisponível agora)"),
    }
}

/// Ordem na lista: aparelhos do PipeWire (pelo nome amigável) antes dos nomes do ALSA.
fn device_order(devices: &[&AudioDevice]) -> Vec<usize> {
    let mut idx: Vec<usize> = (0..devices.len()).collect();
    idx.sort_by_key(|&i| devices[i].description.is_none());
    idx
}

/// Reconstrói o combo: "Padrão do sistema" + dispositivos utilizáveis (+ o atual, se sumiu).
fn fill_devices(
    row: &adw::ComboRow,
    names: &RefCell<Vec<Option<String>>>,
    devices: &[AudioDevice],
    input: bool,
    current: Option<&str>,
    default_label: &str,
    show_all: bool,
) {
    let has_pipewire = devices
        .iter()
        .any(|d| d.name.starts_with(PIPEWIRE_NODE_PREFIX));
    let usable: Vec<&AudioDevice> = devices
        .iter()
        .filter(|d| if input { d.inputs > 0 } else { d.outputs > 0 })
        .filter(|d| !is_alsa_plugin_filter(&d.name) || current == Some(d.name.as_str()))
        // O dispositivo escolhido sempre aparece, mesmo fora da lista curta.
        .filter(|d| {
            show_all || is_common_device(&d.name, has_pipewire) || current == Some(d.name.as_str())
        })
        .collect();
    let mut list: Vec<Option<String>> = vec![None];
    let mut labels: Vec<String> = vec![default_label.to_string()];
    for i in device_order(&usable) {
        let d = usable[i];
        list.push(Some(d.name.clone()));
        labels.push(match &d.description {
            Some(desc) => desc.clone(),
            None => device_label(&d.name),
        });
    }
    if let Some(cur) = current {
        if !list.iter().flatten().any(|n| n == cur) {
            list.push(Some(cur.to_string()));
            labels.push(missing_device_label(cur));
        }
    }
    let pos = current
        .and_then(|c| list.iter().position(|n| n.as_deref() == Some(c)))
        .unwrap_or(0);
    let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
    row.set_model(Some(&gtk::StringList::new(&refs)));
    row.set_selected(pos as u32);
    *names.borrow_mut() = list;
}

/// Abaixo disto (em %), o volume do aparelho do toque no sistema merece aviso.
const LOW_RING_VOLUME: u32 = 20;

/// Saída onde o toque vai tocar, para conferir o volume no PipeWire: `Some(None)` é a saída
/// padrão do sistema; `None`, um dispositivo do ALSA sem volume no PipeWire (ex.: `hw:`).
fn ring_output_node(ring: Option<&str>, playback: Option<&str>) -> Option<Option<String>> {
    match ring.or(playback) {
        None | Some("default" | "pipewire" | "pulse") => Some(None),
        Some(n) => n
            .strip_prefix(PIPEWIRE_NODE_PREFIX)
            .map(|node| Some(node.to_string())),
    }
}

/// Título e legenda do aviso, se o volume do aparelho do toque estiver mudo ou baixo.
fn ring_volume_warning(v: &OutputVolume) -> Option<(String, String)> {
    let name = &v.description;
    if v.muted {
        Some((
            "Aparelho do toque no mudo".into(),
            format!("\"{name}\" está no mudo nas configurações de som do sistema. O toque não vai ser ouvido."),
        ))
    } else if v.percent < LOW_RING_VOLUME {
        Some((
            "Volume baixo no sistema".into(),
            format!(
                "\"{name}\" está em {}% nas configurações de som do sistema. O toque pode não ser ouvido.",
                v.percent
            ),
        ))
    } else {
        None
    }
}

/// Confere, em outra thread (o `pw-dump` pode demorar), o volume do aparelho do toque no
/// sistema e mostra ou esconde o aviso.
fn check_ring_volume(i: &Rc<Inner>) {
    let id = i.ring_volume_check.get() + 1;
    i.ring_volume_check.set(id);
    let row = &i.rows.ring_low_volume;
    let target = i
        .rows
        .ringtone
        .is_active()
        .then(|| {
            ring_output_node(
                selected_name(&i.rows.ring_device, &i.ring_names.borrow()).as_deref(),
                selected_name(&i.rows.playback, &i.playback_names.borrow()).as_deref(),
            )
        })
        .flatten();
    let Some(node) = target else {
        row.set_visible(false);
        return;
    };
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = tx.send_blocking(pipewire_output_volume(node.as_deref()));
    });
    let weak = Rc::downgrade(i);
    glib::spawn_future_local(async move {
        let Ok(volume) = rx.recv().await else { return };
        let Some(i) = weak.upgrade() else { return };
        if i.ring_volume_check.get() != id {
            return; // a escolha mudou enquanto consultava
        }
        let row = &i.rows.ring_low_volume;
        match volume.as_ref().and_then(ring_volume_warning) {
            Some((title, subtitle)) => {
                row.set_title(&title);
                row.set_subtitle(&subtitle);
                row.set_visible(true);
            }
            None => row.set_visible(false),
        }
    });
}

fn update_hw_warning(i: &Inner) {
    let direct = [
        selected_name(&i.rows.capture, &i.capture_names.borrow()),
        selected_name(&i.rows.playback, &i.playback_names.borrow()),
        selected_name(&i.rows.ring_device, &i.ring_names.borrow()),
    ]
    .iter()
    .flatten()
    .any(|n| is_direct_hardware(n));
    i.rows.hw_warning.set_visible(direct);
}

fn text(row: &impl IsA<gtk::Editable>) -> String {
    row.text().trim().to_string()
}

/// Controle deslizante de 0 a 200%, com marca em 100%.
fn percent_scale(value: u32) -> gtk::Scale {
    let scale = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 200.0, 5.0);
    scale.set_value(value.min(200) as f64);
    scale.set_draw_value(true);
    scale.set_value_pos(gtk::PositionType::Right);
    scale.set_format_value_func(|_, v| format!("{v:.0}%"));
    scale.add_mark(100.0, gtk::PositionType::Bottom, None);
    scale.set_width_request(230);
    scale.set_valign(gtk::Align::Center);
    scale
}

fn build_rows(initial: &Config) -> Rows {
    let c = initial;
    let server = adw::EntryRow::builder()
        .title("Servidor (host ou host:porta)")
        .build();
    server.set_text(&c.account.server);
    let username = adw::EntryRow::builder().title("Ramal").build();
    username.set_text(&c.account.username);
    let password = adw::PasswordEntryRow::builder().title("Senha").build();
    let display_name = adw::EntryRow::builder()
        .title("Nome de exibição (opcional)")
        .build();
    display_name.set_text(c.account.display_name.as_deref().unwrap_or(""));
    let transport = adw::ComboRow::builder()
        .title("Transporte")
        .model(&gtk::StringList::new(&["UDP", "TCP", "TLS"]))
        .selected(match c.account.transport {
            Transport::Udp => 0,
            Transport::Tcp => 1,
            Transport::Tls => 2,
        })
        .build();

    let srtp = adw::ComboRow::builder()
        .title("Áudio criptografado (SRTP)")
        .subtitle("Exige o transporte TLS. \"Obrigatório\" recusa chamadas sem criptografia.")
        .model(&gtk::StringList::new(&[
            "Desligado",
            "Opcional",
            "Obrigatório",
        ]))
        .selected(match c.account.srtp {
            Srtp::Off => 0,
            Srtp::Optional => 1,
            Srtp::Required => 2,
        })
        .build();

    let capture = adw::ComboRow::builder().title("Microfone").build();
    let playback = adw::ComboRow::builder()
        .title("Alto-falante / fone")
        .build();
    let hw_warning = adw::ActionRow::builder()
        .title("Acesso direto ao hardware")
        .subtitle(
            "Pode conflitar com o PipeWire e derrubar o áudio do sistema. \
             Prefira \"Padrão do sistema\" ou um aparelho pelo nome.",
        )
        .visible(false)
        .build();
    hw_warning.add_prefix(&gtk::Image::from_icon_name("dialog-warning-symbolic"));
    let echo = adw::ComboRow::builder()
        .title("Cancelamento de eco")
        .model(&gtk::StringList::new(&ECHO_LABELS))
        .selected(
            ECHO_VALUES
                .iter()
                .position(|v| *v == c.audio.echo_canceller)
                .unwrap_or(0) as u32,
        )
        .build();
    let noise = adw::SwitchRow::builder()
        .title("Supressão de ruído")
        .subtitle("Reduz ruído constante. Não separa vozes. Só nos algoritmos WebRTC.")
        .active(c.audio.noise_suppression)
        .build();
    let gain = adw::SwitchRow::builder()
        .title("Ganho automático do microfone")
        .subtitle("Só no WebRTC AEC3.")
        .active(c.audio.auto_gain)
        .build();
    let echo_tail =
        adw::SpinRow::with_range(MIN_ECHO_TAIL_MS as f64, MAX_ECHO_TAIL_MS as f64, 10.0);
    echo_tail.set_title("Duração do eco (ms)");
    echo_tail.set_subtitle(
        "Quanto eco o cancelador apaga. Padrão: 200. Aumente se o outro lado ouvir a própria voz de volta.",
    );
    echo_tail.set_value(c.audio.echo_tail_ms.unwrap_or(DEFAULT_ECHO_TAIL_MS) as f64);
    {
        // Supressão e ganho só existem em certos algoritmos: nos outros, ficam desabilitados
        // (o valor escolhido continua salvo, para quando voltar a um algoritmo WebRTC).
        let update = {
            let (noise, gain, tail) = (noise.clone(), gain.clone(), echo_tail.clone());
            move |row: &adw::ComboRow| {
                let ec = ECHO_VALUES[(row.selected() as usize).min(ECHO_VALUES.len() - 1)];
                let (has_noise, has_gain) = echo_features(ec);
                tail.set_sensitive(ec != EchoCanceller::Off);
                noise.set_sensitive(has_noise);
                gain.set_sensitive(has_gain);
            }
        };
        update(&echo);
        echo.connect_selected_notify(update);
    }

    let ringtone = adw::SwitchRow::builder()
        .title("Toque de chamada")
        .subtitle("Toca um som quando chega uma chamada.")
        .active(c.audio.ringtone)
        .build();
    let ring_volume = percent_scale(c.audio.ringtone_volume);
    let ring_test = gtk::ToggleButton::builder()
        .label("Testar")
        .tooltip_text("Toca o toque para ouvir o volume")
        .valign(gtk::Align::Center)
        .build();
    let ring_volume_row = adw::ActionRow::builder()
        .title("Volume do toque")
        .subtitle("100% = volume original.")
        .build();
    ring_volume_row.add_suffix(&ring_volume);
    ring_volume_row.add_suffix(&ring_test);

    let show_all = adw::SwitchRow::builder()
        .title("Mostrar todos os dispositivos")
        .subtitle("Avançado: inclui os nomes do ALSA (pipewire, default, hw:, dmix, HDMI…).")
        .build();
    let mic_gain = percent_scale(c.audio.mic_gain);
    let mic_gain_row = adw::ActionRow::builder()
        .title("Ganho do microfone")
        .subtitle("100% = sem alteração. Aumente se o outro lado ouve baixo.")
        .build();
    mic_gain_row.add_suffix(&mic_gain);
    let mic_bar = level_bar(150, "Nível do microfone");
    let mic_test = gtk::ToggleButton::builder()
        .label("Testar")
        .valign(gtk::Align::Center)
        .build();
    let mic_row = adw::ActionRow::builder()
        .title("Nível do microfone")
        .subtitle("Ative o teste e fale: a barra deve se mexer.")
        .build();
    mic_row.add_suffix(&mic_bar);
    mic_row.add_suffix(&mic_test);
    let ring_device = adw::ComboRow::builder()
        .title("Dispositivo do toque")
        .subtitle("Ex.: o alto-falante do notebook, com a conversa no fone.")
        .build();
    let ring_low_volume = adw::ActionRow::builder().visible(false).build();
    ring_low_volume.add_prefix(&gtk::Image::from_icon_name("dialog-warning-symbolic"));

    let known = |name: &str| c.codecs.iter().any(|x| x.eq_ignore_ascii_case(name));
    let codecs = CODECS
        .iter()
        .map(|(name, label)| {
            (
                *name,
                adw::SwitchRow::builder()
                    .title(*label)
                    .active(known(name))
                    .build(),
            )
        })
        .collect();

    let port = adw::SpinRow::with_range(0.0, 65535.0, 1.0);
    port.set_title("Porta SIP local (0 = automática)");
    port.set_value(c.network.local_port as f64);
    let keepalive = adw::SpinRow::with_range(0.0, 600.0, 5.0);
    keepalive.set_title("Keep-alive (segundos, 0 = desligado)");
    keepalive.set_value(c.network.keepalive_secs as f64);

    let tls_verify = adw::SwitchRow::builder()
        .title("Validar certificado do servidor (TLS)")
        .subtitle(
            "Recomendado. Desligar aceita qualquer servidor e permite que alguém se passe por ele.",
        )
        .active(c.network.tls_verify)
        .build();
    let tls_ca = adw::EntryRow::builder()
        .title("Arquivo da CA do servidor (TLS, opcional)")
        .build();
    tls_ca.set_text(c.network.tls_ca_file.as_deref().unwrap_or(""));

    let stun = adw::EntryRow::builder()
        .title("Servidor STUN (atrás de NAT, opcional)")
        .build();
    stun.set_text(c.network.stun_server.as_deref().unwrap_or(""));
    let ice = adw::SwitchRow::builder()
        .title("ICE")
        .subtitle(
            "Procura um caminho de áudio através do NAT. O ramal do PBX também precisa ter ICE.",
        )
        .active(c.network.ice)
        .build();
    let background = adw::SwitchRow::builder()
        .title("Continuar em segundo plano ao fechar a janela")
        .subtitle(
            "Segue registrado e recebendo chamadas. Sair de verdade: menu ou ícone da bandeja.",
        )
        .active(c.ui.background)
        .build();
    let autostart = adw::SwitchRow::builder()
        .title("Iniciar com a sessão")
        .subtitle("Abre escondido, só com o ícone da bandeja.")
        .active(c.ui.autostart)
        .build();

    let dial_prefix = adw::EntryRow::builder()
        .title("Prefixo para ligações externas (ex.: 0; vazio = nenhum)")
        .input_purpose(gtk::InputPurpose::Digits)
        .build();
    dial_prefix.set_text(&c.dial.outside_prefix);
    let extension_digits = adw::SpinRow::with_range(1.0, 10.0, 1.0);
    extension_digits.set_title("Dígitos dos ramais");
    extension_digits.set_subtitle(
        "Números com exatamente esse tamanho são ramais e vão sem prefixo. Os demais recebem o \
         prefixo, a não ser que já comecem com ele.",
    );
    extension_digits.set_value(f64::from(c.dial.extension_digits));

    for combo in [&transport, &srtp, &capture, &playback, &echo, &ring_device] {
        show_full_text(combo);
    }
    Rows {
        server,
        username,
        password,
        display_name,
        transport,
        srtp,
        dial_prefix,
        extension_digits,
        capture,
        playback,
        hw_warning,
        echo,
        echo_tail,
        noise,
        gain,
        ringtone,
        ring_volume,
        ring_volume_row,
        ring_test,
        ring_device,
        ring_low_volume,
        show_all,
        mic_test,
        mic_bar,
        mic_row,
        mic_gain,
        mic_gain_row,
        codecs,
        port,
        keepalive,
        tls_verify,
        tls_ca,
        stun,
        ice,
        background,
        autostart,
    }
}

/// Uma aba: página de preferências com os grupos dados.
fn tab(groups: &[adw::PreferencesGroup]) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();
    for g in groups {
        page.add(g);
    }
    page
}

/// Monta as abas (Conta, Áudio, Codecs, Rede, Janela) num `ViewStack`.
fn build_tabs(rows: &Rows, password_note: &str) -> adw::ViewStack {
    let account = adw::PreferencesGroup::builder()
        .title("Conta")
        .description(password_note)
        .build();
    for w in [
        rows.server.upcast_ref::<gtk::Widget>(),
        rows.username.upcast_ref(),
        rows.password.upcast_ref(),
        rows.display_name.upcast_ref(),
        rows.transport.upcast_ref(),
        rows.srtp.upcast_ref(),
    ] {
        account.add(w);
    }
    let dialing = adw::PreferencesGroup::builder()
        .title("Discagem")
        .description(
            "Números colados ou digitados com parênteses, espaços e traços são limpos sozinhos.",
        )
        .build();
    dialing.add(&rows.dial_prefix);
    dialing.add(&rows.extension_digits);

    let devices = adw::PreferencesGroup::builder()
        .title("Dispositivos")
        .build();
    for w in [
        rows.capture.upcast_ref::<gtk::Widget>(),
        rows.playback.upcast_ref(),
        rows.ring_device.upcast_ref(),
        rows.ring_low_volume.upcast_ref(),
        rows.show_all.upcast_ref(),
        rows.hw_warning.upcast_ref(),
    ] {
        devices.add(w);
    }
    let mic = adw::PreferencesGroup::builder().title("Microfone").build();
    for w in [
        rows.mic_gain_row.upcast_ref::<gtk::Widget>(),
        rows.mic_row.upcast_ref(),
        rows.echo.upcast_ref(),
        rows.echo_tail.upcast_ref(),
        rows.noise.upcast_ref(),
        rows.gain.upcast_ref(),
    ] {
        mic.add(w);
    }
    let ring = adw::PreferencesGroup::builder().title("Toque").build();
    ring.add(&rows.ringtone);
    ring.add(&rows.ring_volume_row);

    let codecs = adw::PreferencesGroup::builder()
        .title("Codecs")
        .description("Ordem de preferência: Opus, G.722, A-law, µ-law (o servidor também precisa habilitá-los).")
        .build();
    for (_, row) in &rows.codecs {
        codecs.add(row);
    }

    let net = adw::PreferencesGroup::builder().title("Conexão").build();
    net.add(&rows.port);
    net.add(&rows.keepalive);
    let tls = adw::PreferencesGroup::builder().title("TLS").build();
    tls.add(&rows.tls_verify);
    tls.add(&rows.tls_ca);
    let nat = adw::PreferencesGroup::builder().title("NAT").build();
    nat.add(&rows.stun);
    nat.add(&rows.ice);

    let window = adw::PreferencesGroup::builder().title("Janela").build();
    window.add(&rows.background);
    window.add(&rows.autostart);

    let stack = adw::ViewStack::new();
    for (content, title, icon) in [
        (tab(&[account, dialing]), "Conta", "avatar-default-symbolic"),
        (
            tab(&[devices, mic, ring]),
            "Áudio",
            "audio-speakers-symbolic",
        ),
        (
            tab(&[codecs]),
            "Codecs",
            "media-playlist-consecutive-symbolic",
        ),
        (tab(&[net, tls, nat]), "Rede", "network-wired-symbolic"),
        (tab(&[window]), "Janela", "window-new-symbolic"),
    ] {
        stack.add_titled_with_icon(&content, Some(title), title, icon);
    }
    stack
}

/// Lê os widgets e monta a configuração (validada). Função separada para ser testável.
fn collect(i: &Inner) -> Result<SavedSettings, String> {
    let r = &i.rows;
    let mut cfg = i.initial.clone();

    cfg.account.server = text(&r.server);
    cfg.account.username = text(&r.username);
    let dn = text(&r.display_name);
    cfg.account.display_name = (!dn.is_empty()).then_some(dn);
    cfg.account.transport = match r.transport.selected() {
        1 => Transport::Tcp,
        2 => Transport::Tls,
        _ => Transport::Udp,
    };
    cfg.account.srtp = match r.srtp.selected() {
        1 => Srtp::Optional,
        2 => Srtp::Required,
        _ => Srtp::Off,
    };
    cfg.dial.outside_prefix = text(&r.dial_prefix);
    cfg.dial.extension_digits = r.extension_digits.value().round() as u8;

    cfg.audio.capture_device = selected_name(&r.capture, &i.capture_names.borrow());
    cfg.audio.playback_device = selected_name(&r.playback, &i.playback_names.borrow());
    cfg.audio.echo_canceller = ECHO_VALUES[(r.echo.selected() as usize).min(ECHO_VALUES.len() - 1)];
    cfg.audio.echo_tail_ms = echo_tail_to_config(
        r.echo_tail.value().round() as u32,
        i.initial.audio.echo_tail_ms,
    );
    cfg.audio.noise_suppression = r.noise.is_active();
    cfg.audio.auto_gain = r.gain.is_active();
    cfg.audio.ringtone = r.ringtone.is_active();
    cfg.audio.mic_gain = r.mic_gain.value().round() as u32;
    cfg.audio.ringtone_volume = r.ring_volume.value().round() as u32;
    cfg.audio.ringtone_device = selected_name(&r.ring_device, &i.ring_names.borrow());

    cfg.codecs = merge_codecs(
        &i.initial.codecs,
        &r.codecs
            .iter()
            .map(|(n, row)| (*n, row.is_active()))
            .collect::<Vec<_>>(),
    );

    cfg.network.local_port = r.port.value().round() as u16;
    cfg.network.keepalive_secs = r.keepalive.value().round() as u32;
    cfg.network.tls_verify = r.tls_verify.is_active();
    let ca = text(&r.tls_ca);
    cfg.network.tls_ca_file = (!ca.is_empty()).then_some(ca);
    let stun = text(&r.stun);
    cfg.network.stun_server = (!stun.is_empty()).then_some(stun);
    cfg.network.ice = r.ice.is_active();
    cfg.ui.background = r.background.is_active();
    cfg.ui.autostart = r.autostart.is_active();

    cfg.validate().map_err(|e| e.to_string())?;
    let pw = r.password.text().to_string();
    Ok(SavedSettings {
        config: cfg,
        password: (!pw.is_empty()).then_some(pw),
    })
}

/// Mantém a ordem e os codecs desconhecidos da configuração atual; aplica as chaves ligadas/
/// desligadas e acrescenta no fim, na ordem padrão, os recém-ligados.
pub fn merge_codecs(current: &[String], switches: &[(&str, bool)]) -> Vec<String> {
    let state = |name: &str| {
        switches
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, on)| *on)
    };
    let mut out: Vec<String> = current
        .iter()
        .filter(|c| state(c).unwrap_or(true)) // desconhecidos ficam
        .cloned()
        .collect();
    for (name, on) in switches {
        if *on && !out.iter().any(|c| c.eq_ignore_ascii_case(name)) {
            out.push((*name).to_string());
        }
    }
    out
}

/// Abre o diálogo. `on_save` devolve a mensagem de sucesso ou o erro a mostrar no diálogo.
pub fn open(
    initial: Config,
    devices: &[AudioDevice],
    password_note: &str,
    on_save: impl Fn(SavedSettings) -> Result<String, String> + 'static,
    on_preview: impl Fn(Preview) + 'static,
) -> SettingsHandle {
    let on_preview = Rc::new(on_preview);
    let rows = build_rows(&initial);
    let tabs = build_tabs(&rows, password_note);
    let switcher = adw::ViewSwitcher::builder()
        .stack(&tabs)
        .policy(adw::ViewSwitcherPolicy::Wide)
        .halign(gtk::Align::Center)
        .margin_bottom(6)
        .build();

    let toasts = adw::ToastOverlay::new();
    let cancel = gtk::Button::with_label("Cancelar");
    let save = gtk::Button::with_label("Salvar");
    save.add_css_class("suggested-action");
    let header = adw::HeaderBar::builder()
        .title_widget(&adw::WindowTitle::new("Configurações", ""))
        .build();
    header.set_show_end_title_buttons(false);
    header.set_show_start_title_buttons(false);
    header.pack_start(&cancel);
    header.pack_end(&save);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.add_top_bar(&switcher);
    toolbar.set_content(Some(&tabs));
    toasts.set_child(Some(&toolbar));

    // Janela própria (e não adw::Dialog): o Dialog nunca passa da largura da janela principal,
    // que é estreita, e viraria uma folha apertada.
    let dialog = adw::Window::builder()
        .title("Configurações")
        .modal(true)
        .default_width(760)
        .default_height(720)
        .content(&toasts)
        .build();
    let esc = gtk::EventControllerKey::new();
    {
        let dialog = dialog.clone();
        esc.connect_key_pressed(move |_, key, _, _| {
            if key == gtk::gdk::Key::Escape {
                dialog.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
    }
    dialog.add_controller(esc);

    let inner = Rc::new(Inner {
        dialog: dialog.clone(),
        toasts,
        rows,
        initial: initial.clone(),
        capture_names: RefCell::new(vec![None]),
        playback_names: RefCell::new(vec![None]),
        ring_names: RefCell::new(vec![None]),
        devices: RefCell::new(devices.to_vec()),
        ring_volume_check: Cell::new(0),
    });
    fill_devices(
        &inner.rows.capture,
        &inner.capture_names,
        devices,
        true,
        initial.audio.capture_device.as_deref(),
        SYSTEM_DEFAULT,
        false,
    );
    fill_devices(
        &inner.rows.playback,
        &inner.playback_names,
        devices,
        false,
        initial.audio.playback_device.as_deref(),
        SYSTEM_DEFAULT,
        false,
    );
    fill_devices(
        &inner.rows.ring_device,
        &inner.ring_names,
        devices,
        false,
        initial.audio.ringtone_device.as_deref(),
        SAME_AS_CALL,
        false,
    );
    // Ganho e volume do toque valem na hora (dá para ouvir/ver o efeito no teste); Cancelar
    // volta ao salvo.
    {
        let f = on_preview.clone();
        inner
            .rows
            .mic_gain
            .connect_value_changed(move |sc| f(Preview::MicGain(sc.value().round() as u32)));
        let f = on_preview.clone();
        inner
            .rows
            .ring_volume
            .connect_value_changed(move |sc| f(Preview::RingVolume(sc.value().round() as u32)));
        let f = on_preview.clone();
        inner
            .rows
            .ring_test
            .connect_toggled(move |b| f(Preview::RingTest(b.is_active())));
    }
    {
        // Teste do microfone: liga/desliga pelo botão e acompanha a troca de dispositivo.
        let on_mic = on_preview.clone();
        let weak = Rc::downgrade(&inner);
        let f = on_mic.clone();
        inner.rows.mic_test.connect_toggled(move |b| {
            let Some(i) = weak.upgrade() else { return };
            if b.is_active() {
                f(Preview::MicTest(Some(selected_name(
                    &i.rows.capture,
                    &i.capture_names.borrow(),
                ))));
            } else {
                f(Preview::MicTest(None));
                i.rows.mic_bar.set_value(0.0);
            }
        });
        let weak = Rc::downgrade(&inner);
        inner.rows.capture.connect_selected_notify(move |_| {
            if let Some(i) = weak.upgrade() {
                if i.rows.mic_test.is_active() {
                    on_mic(Preview::MicTest(Some(selected_name(
                        &i.rows.capture,
                        &i.capture_names.borrow(),
                    ))));
                }
            }
        });
    }
    {
        let weak = Rc::downgrade(&inner);
        inner.rows.show_all.connect_active_notify(move |_| {
            if let Some(i) = weak.upgrade() {
                refill(&i);
            }
        });
    }
    update_hw_warning(&inner);
    {
        // Sem toque, o dispositivo e o volume do toque não fazem sentido.
        let ring_rows = [
            inner.rows.ring_device.clone().upcast::<gtk::Widget>(),
            inner.rows.ring_volume_row.clone().upcast(),
        ];
        let test = inner.rows.ring_test.clone();
        let update = move |on: bool| {
            for row in &ring_rows {
                row.set_sensitive(on);
            }
            if !on {
                test.set_active(false);
            }
        };
        update(inner.rows.ringtone.is_active());
        inner
            .rows
            .ringtone
            .connect_active_notify(move |sw| update(sw.is_active()));
    }
    for combo in [
        &inner.rows.capture,
        &inner.rows.playback,
        &inner.rows.ring_device,
    ] {
        let weak = Rc::downgrade(&inner);
        combo.connect_selected_notify(move |_| {
            if let Some(i) = weak.upgrade() {
                update_hw_warning(&i);
                check_ring_volume(&i);
            }
        });
    }
    {
        let weak = Rc::downgrade(&inner);
        inner.rows.ringtone.connect_active_notify(move |_| {
            if let Some(i) = weak.upgrade() {
                check_ring_volume(&i);
            }
        });
    }
    check_ring_volume(&inner);

    {
        let dialog = dialog.clone();
        cancel.connect_clicked(move |_| {
            dialog.close();
        });
    }
    {
        let weak = Rc::downgrade(&inner);
        let on_save = Rc::new(on_save);
        save.connect_clicked(glib::clone!(
            #[strong]
            on_save,
            move |_| {
                let Some(i) = weak.upgrade() else { return };
                let result = collect(&i).and_then(|s| on_save(s));
                match result {
                    Ok(msg) => {
                        // o aviso de sucesso é mostrado pela janela principal
                        i.dialog.close();
                        let _ = msg;
                    }
                    Err(e) => i.toasts.add_toast(adw::Toast::new(&e)),
                }
            }
        ));
    }

    SettingsHandle { inner }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn codecs_keep_order_and_unknowns() {
        let all_on = [
            ("opus", true),
            ("G722", true),
            ("PCMA", true),
            ("PCMU", true),
        ];
        // ordem do usuário preservada; "speex" (desconhecido) fica
        assert_eq!(
            merge_codecs(&v(&["PCMU", "speex", "opus"]), &all_on),
            v(&["PCMU", "speex", "opus", "G722", "PCMA"])
        );
    }

    #[test]
    fn codecs_switched_off_are_removed_case_insensitively() {
        let sw = [
            ("opus", false),
            ("G722", true),
            ("PCMA", true),
            ("PCMU", false),
        ];
        assert_eq!(
            merge_codecs(&v(&["OPUS", "G722", "pcmu"]), &sw),
            v(&["G722", "PCMA"])
        );
    }

    #[test]
    fn codecs_from_empty_follow_default_order() {
        let sw = [
            ("opus", true),
            ("G722", false),
            ("PCMA", true),
            ("PCMU", true),
        ];
        assert_eq!(merge_codecs(&[], &sw), v(&["opus", "PCMA", "PCMU"]));
    }

    #[test]
    fn short_list_keeps_servers_and_cards_only() {
        for n in ["pipewire", "pulse", "default", "plughw:CARD=C3210,DEV=0"] {
            assert!(is_common_device(n, false), "{n}");
        }
        for n in [
            "hw:CARD=PCH,DEV=0",
            "hdmi:CARD=PCH,DEV=1",
            "dmix:CARD=PCH,DEV=3",
            "surround51:CARD=PCH,DEV=0",
            "sysdefault:CARD=PCH",
            "front:CARD=PCH,DEV=0",
        ] {
            assert!(!is_common_device(n, false), "{n}");
        }
    }

    #[test]
    fn echo_tail_default_stays_unset() {
        assert_eq!(echo_tail_to_config(200, None), None);
        assert_eq!(echo_tail_to_config(250, None), Some(250));
        assert_eq!(echo_tail_to_config(200, Some(300)), Some(200));
    }

    #[test]
    fn echo_features_follow_the_algorithm() {
        assert_eq!(echo_features(EchoCanceller::Webrtc3), (true, true));
        assert_eq!(echo_features(EchoCanceller::Webrtc), (true, false));
        assert_eq!(echo_features(EchoCanceller::Speex), (false, false));
        assert_eq!(echo_features(EchoCanceller::Off), (false, false));
    }

    #[test]
    fn with_pipewire_short_list_has_only_its_devices() {
        let node = "pipewire:NODE=alsa_output.pci-0000_00_1f.3.analog-stereo";
        assert!(is_common_device(node, true));
        for n in ["pipewire", "pulse", "default", "plughw:CARD=PCH,DEV=0"] {
            assert!(!is_common_device(n, true), "{n}");
        }
    }

    #[test]
    fn pipewire_devices_first_and_missing_label() {
        let dev = |name: &str, desc: Option<&str>| AudioDevice {
            id: 0,
            name: name.into(),
            description: desc.map(Into::into),
            driver: "ALSA".into(),
            inputs: 0,
            outputs: 1,
        };
        let list = [
            dev("pipewire", None),
            dev("pipewire:NODE=a", Some("Áudio interno")),
            dev("default", None),
            dev("pipewire:NODE=b", Some("Fone USB")),
        ];
        let refs: Vec<&AudioDevice> = list.iter().collect();
        assert_eq!(device_order(&refs), vec![1, 3, 0, 2]);
        assert_eq!(
            missing_device_label("pipewire:NODE=alsa_output.usb-X"),
            "alsa_output.usb-X (desconectado)"
        );
        assert_eq!(missing_device_label("hw:1"), "hw:1 (indisponível agora)");
    }

    #[test]
    fn ring_volume_check_target_and_warning() {
        let node = "pipewire:NODE=alsa_output.pci";
        assert_eq!(
            ring_output_node(Some(node), None),
            Some(Some("alsa_output.pci".into()))
        );
        // "mesmo da chamada": vale a saída da chamada
        assert_eq!(
            ring_output_node(None, Some(node)),
            Some(Some("alsa_output.pci".into()))
        );
        assert_eq!(ring_output_node(None, None), Some(None));
        assert_eq!(ring_output_node(Some("pipewire"), Some(node)), Some(None));
        assert_eq!(ring_output_node(Some("plughw:CARD=PCH,DEV=0"), None), None);

        let vol = |percent, muted| OutputVolume {
            description: "Áudio interno".into(),
            percent,
            muted,
        };
        let (title, sub) = ring_volume_warning(&vol(3, false)).unwrap();
        assert_eq!(title, "Volume baixo no sistema");
        assert!(sub.contains("\"Áudio interno\" está em 3%"), "{sub}");
        assert!(ring_volume_warning(&vol(80, true))
            .unwrap()
            .0
            .contains("mudo"));
        assert_eq!(ring_volume_warning(&vol(LOW_RING_VOLUME, false)), None);
    }

    #[test]
    fn alsa_plugin_filters_are_hidden() {
        for n in [
            "speex",
            "upmix",
            "vdownmix",
            "speexrate",
            "jack",
            "usbstream:CARD=PCH",
        ] {
            assert!(is_alsa_plugin_filter(n), "{n}");
        }
        for n in [
            "pipewire",
            "pulse",
            "default",
            "plughw:CARD=PCH,DEV=0",
            "dmix:CARD=PCH,DEV=0",
        ] {
            assert!(!is_alsa_plugin_filter(n), "{n}");
        }
    }

    #[test]
    fn device_labels_and_hardware_detection() {
        assert_eq!(device_label("pipewire"), "pipewire");
        assert_eq!(
            device_label("plughw:CARD=PCH,DEV=0"),
            "plughw:CARD=PCH,DEV=0 (hardware direto)"
        );
        assert_eq!(device_label("default"), "default");
        assert!(is_direct_hardware("hw:CARD=PCH,DEV=0") && is_direct_hardware("plughw:CARD=USB"));
        assert!(!is_direct_hardware("pipewire") && !is_direct_hardware("hdmi:CARD=PCH"));
    }
}
