//! Diálogo de configurações (conta, áudio, codecs, rede). Só monta widgets e converte de/para
//! `Config`; salvar e reiniciar a sessão é feito pelo `App` (callback `on_save`).

use adw::prelude::*;
use alolinux_core::config::{EchoCanceller, Srtp, Transport};
use alolinux_core::{AudioDevice, Config};
use gtk::glib;
use std::cell::RefCell;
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
/// (nome do codec no PJSIP, rótulo)
const CODECS: [(&str, &str); 4] = [
    ("opus", "Opus"),
    ("G722", "G.722 (banda larga)"),
    ("PCMA", "G.711 A-law"),
    ("PCMU", "G.711 µ-law"),
];
const SYSTEM_DEFAULT: &str = "Padrão do sistema";
const SAME_AS_CALL: &str = "Mesmo da chamada";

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
    capture: adw::ComboRow,
    playback: adw::ComboRow,
    hw_warning: adw::ActionRow,
    echo: adw::ComboRow,
    noise: adw::SwitchRow,
    gain: adw::SwitchRow,
    ringtone: adw::SwitchRow,
    ring_device: adw::ComboRow,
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
        "pipewire" => "pipewire (recomendado)".to_string(),
        n if is_direct_hardware(n) => format!("{n} (hardware direto)"),
        n => n.to_string(),
    }
}

/// Dispositivos que cabem numa lista curta: os servidores de som (`pipewire`, `pulse`, `default`)
/// e as placas (`plughw:`). O resto do ALSA (hw, dmix, hdmi, surround, front...) só aparece
/// em "Mostrar todos os dispositivos".
fn is_common_device(name: &str) -> bool {
    matches!(name, "pipewire" | "pulse" | "default") || name.starts_with("plughw:")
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
    let mut list: Vec<Option<String>> = vec![None];
    list.extend(
        devices
            .iter()
            .filter(|d| if input { d.inputs > 0 } else { d.outputs > 0 })
            // O dispositivo escolhido sempre aparece, mesmo fora da lista curta.
            .filter(|d| show_all || is_common_device(&d.name) || current == Some(d.name.as_str()))
            .map(|d| Some(d.name.clone())),
    );
    let mut labels: Vec<String> = vec![default_label.to_string()];
    labels.extend(list.iter().flatten().map(|n| device_label(n)));
    if let Some(cur) = current {
        if !list.iter().flatten().any(|n| n == cur) {
            list.push(Some(cur.to_string()));
            labels.push(format!("{cur} (indisponível agora)"));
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
             Prefira \"pipewire\" ou \"Padrão do sistema\".",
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
        .subtitle("Só no WebRTC AEC3. Ainda não medido.")
        .active(c.audio.auto_gain)
        .build();

    let ringtone = adw::SwitchRow::builder()
        .title("Toque de chamada")
        .subtitle("Toca um som quando chega uma chamada.")
        .active(c.audio.ringtone)
        .build();

    let show_all = adw::SwitchRow::builder()
        .title("Mostrar todos os dispositivos")
        .subtitle("Avançado: inclui hw:, dmix, HDMI e outros nomes do ALSA.")
        .build();
    let mic_gain = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 200.0, 5.0);
    mic_gain.set_value(c.audio.mic_gain.min(200) as f64);
    mic_gain.set_draw_value(true);
    mic_gain.set_value_pos(gtk::PositionType::Right);
    mic_gain.set_format_value_func(|_, v| format!("{v:.0}%"));
    mic_gain.add_mark(100.0, gtk::PositionType::Bottom, None);
    mic_gain.set_width_request(230);
    mic_gain.set_valign(gtk::Align::Center);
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
        capture,
        playback,
        hw_warning,
        echo,
        noise,
        gain,
        ringtone,
        ring_device,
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

fn build_page(rows: &Rows, password_note: &str) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::new();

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
    page.add(&account);

    let audio = adw::PreferencesGroup::builder().title("Áudio").build();
    for w in [
        rows.capture.upcast_ref::<gtk::Widget>(),
        rows.playback.upcast_ref(),
        rows.ring_device.upcast_ref(),
        rows.mic_gain_row.upcast_ref(),
        rows.mic_row.upcast_ref(),
        rows.hw_warning.upcast_ref(),
        rows.echo.upcast_ref(),
        rows.noise.upcast_ref(),
        rows.gain.upcast_ref(),
        rows.ringtone.upcast_ref(),
        rows.show_all.upcast_ref(),
    ] {
        audio.add(w);
    }
    page.add(&audio);

    let codecs = adw::PreferencesGroup::builder()
        .title("Codecs")
        .description("Ordem de preferência: Opus, G.722, A-law, µ-law (o servidor também precisa habilitá-los).")
        .build();
    for (_, row) in &rows.codecs {
        codecs.add(row);
    }
    page.add(&codecs);

    let net = adw::PreferencesGroup::builder().title("Rede").build();
    net.add(&rows.port);
    net.add(&rows.keepalive);
    net.add(&rows.tls_verify);
    net.add(&rows.tls_ca);
    net.add(&rows.stun);
    net.add(&rows.ice);
    page.add(&net);

    let window = adw::PreferencesGroup::builder().title("Janela").build();
    window.add(&rows.background);
    window.add(&rows.autostart);
    page.add(&window);
    page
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

    cfg.audio.capture_device = selected_name(&r.capture, &i.capture_names.borrow());
    cfg.audio.playback_device = selected_name(&r.playback, &i.playback_names.borrow());
    cfg.audio.echo_canceller = ECHO_VALUES[(r.echo.selected() as usize).min(ECHO_VALUES.len() - 1)];
    cfg.audio.noise_suppression = r.noise.is_active();
    cfg.audio.auto_gain = r.gain.is_active();
    cfg.audio.ringtone = r.ringtone.is_active();
    cfg.audio.mic_gain = r.mic_gain.value().round() as u32;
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
    on_mic_test: impl Fn(Option<Option<String>>) + 'static,
    on_mic_gain: impl Fn(u32) + 'static,
) -> SettingsHandle {
    let rows = build_rows(&initial);
    let page = build_page(&rows, password_note);

    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&page));
    let cancel = gtk::Button::with_label("Cancelar");
    let save = gtk::Button::with_label("Salvar");
    save.add_css_class("suggested-action");
    let header = adw::HeaderBar::new();
    header.set_show_end_title_buttons(false);
    header.set_show_start_title_buttons(false);
    header.pack_start(&cancel);
    header.pack_end(&save);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    toolbar.set_content(Some(&toasts));

    // Janela própria (e não adw::Dialog): o Dialog nunca passa da largura da janela principal,
    // que é estreita, e viraria uma folha apertada.
    let dialog = adw::Window::builder()
        .title("Configurações")
        .modal(true)
        .default_width(760)
        .default_height(720)
        .content(&toolbar)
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
    // O ganho vale na hora (a barra do teste mostra o efeito); Cancelar volta ao salvo.
    inner
        .rows
        .mic_gain
        .connect_value_changed(move |sc| on_mic_gain(sc.value().round() as u32));
    {
        // Teste do microfone: liga/desliga pelo botão e acompanha a troca de dispositivo.
        let on_mic = Rc::new(on_mic_test);
        let weak = Rc::downgrade(&inner);
        let f = on_mic.clone();
        inner.rows.mic_test.connect_toggled(move |b| {
            let Some(i) = weak.upgrade() else { return };
            if b.is_active() {
                f(Some(selected_name(
                    &i.rows.capture,
                    &i.capture_names.borrow(),
                )));
            } else {
                f(None);
                i.rows.mic_bar.set_value(0.0);
            }
        });
        let weak = Rc::downgrade(&inner);
        inner.rows.capture.connect_selected_notify(move |_| {
            if let Some(i) = weak.upgrade() {
                if i.rows.mic_test.is_active() {
                    on_mic(Some(selected_name(
                        &i.rows.capture,
                        &i.capture_names.borrow(),
                    )));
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
        let row = inner.rows.ring_device.clone();
        inner
            .rows
            .ringtone
            .connect_active_notify(move |sw| row.set_sensitive(sw.is_active()));
        inner
            .rows
            .ring_device
            .set_sensitive(inner.rows.ringtone.is_active());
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
            }
        });
    }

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
            assert!(is_common_device(n), "{n}");
        }
        for n in [
            "hw:CARD=PCH,DEV=0",
            "hdmi:CARD=PCH,DEV=1",
            "dmix:CARD=PCH,DEV=3",
            "surround51:CARD=PCH,DEV=0",
            "sysdefault:CARD=PCH",
            "front:CARD=PCH,DEV=0",
        ] {
            assert!(!is_common_device(n), "{n}");
        }
    }

    #[test]
    fn device_labels_and_hardware_detection() {
        assert_eq!(device_label("pipewire"), "pipewire (recomendado)");
        assert_eq!(
            device_label("plughw:CARD=PCH,DEV=0"),
            "plughw:CARD=PCH,DEV=0 (hardware direto)"
        );
        assert_eq!(device_label("default"), "default");
        assert!(is_direct_hardware("hw:CARD=PCH,DEV=0") && is_direct_hardware("plughw:CARD=USB"));
        assert!(!is_direct_hardware("pipewire") && !is_direct_hardware("hdmi:CARD=PCH"));
    }
}
