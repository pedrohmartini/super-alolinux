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
    codecs: Vec<(&'static str, adw::SwitchRow)>,
    port: adw::SpinRow,
    keepalive: adw::SpinRow,
    tls_verify: adw::SwitchRow,
    tls_ca: adw::EntryRow,
    stun: adw::EntryRow,
    ice: adw::SwitchRow,
}

struct Inner {
    dialog: adw::Dialog,
    toasts: adw::ToastOverlay,
    rows: Rows,
    initial: Config,
    /// Nomes de dispositivo por posição do combo (`None` = padrão do sistema).
    capture_names: RefCell<Vec<Option<String>>>,
    playback_names: RefCell<Vec<Option<String>>>,
}

/// Referência ao diálogo aberto (barata de clonar).
#[derive(Clone)]
pub struct SettingsHandle {
    inner: Rc<Inner>,
}

impl SettingsHandle {
    pub fn present(&self, parent: &impl IsA<gtk::Widget>) {
        self.inner.dialog.present(Some(parent));
    }

    /// Atualiza as listas de dispositivos mantendo o que estava escolhido.
    pub fn set_devices(&self, devices: &[AudioDevice]) {
        let i = &self.inner;
        let cap = selected_name(&i.rows.capture, &i.capture_names.borrow());
        let play = selected_name(&i.rows.playback, &i.playback_names.borrow());
        fill_devices(
            &i.rows.capture,
            &i.capture_names,
            devices,
            true,
            cap.as_deref(),
        );
        fill_devices(
            &i.rows.playback,
            &i.playback_names,
            devices,
            false,
            play.as_deref(),
        );
        update_hw_warning(i);
    }

    pub fn on_closed(&self, f: impl Fn() + 'static) {
        self.inner.dialog.connect_closed(move |_| f());
    }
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

/// Reconstrói o combo: "Padrão do sistema" + dispositivos utilizáveis (+ o atual, se sumiu).
fn fill_devices(
    row: &adw::ComboRow,
    names: &RefCell<Vec<Option<String>>>,
    devices: &[AudioDevice],
    input: bool,
    current: Option<&str>,
) {
    let mut list: Vec<Option<String>> = vec![None];
    list.extend(
        devices
            .iter()
            .filter(|d| if input { d.inputs > 0 } else { d.outputs > 0 })
            .map(|d| Some(d.name.clone())),
    );
    let mut labels: Vec<String> = vec![SYSTEM_DEFAULT.to_string()];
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
        codecs,
        port,
        keepalive,
        tls_verify,
        tls_ca,
        stun,
        ice,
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
        rows.hw_warning.upcast_ref(),
        rows.echo.upcast_ref(),
        rows.noise.upcast_ref(),
        rows.gain.upcast_ref(),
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

    let dialog = adw::Dialog::builder()
        .title("Configurações")
        .content_width(480)
        .content_height(680)
        .child(&toolbar)
        .build();

    let inner = Rc::new(Inner {
        dialog: dialog.clone(),
        toasts,
        rows,
        initial: initial.clone(),
        capture_names: RefCell::new(vec![None]),
        playback_names: RefCell::new(vec![None]),
    });
    fill_devices(
        &inner.rows.capture,
        &inner.capture_names,
        devices,
        true,
        initial.audio.capture_device.as_deref(),
    );
    fill_devices(
        &inner.rows.playback,
        &inner.playback_names,
        devices,
        false,
        initial.audio.playback_device.as_deref(),
    );
    update_hw_warning(&inner);
    for combo in [&inner.rows.capture, &inner.rows.playback] {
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
