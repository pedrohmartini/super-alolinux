//! Janela "Registro de eventos": mostra o fim do arquivo gravado pelo `Backend`. A leitura é
//! feita em outra thread (nunca disco na thread da interface).

use super::App;
use adw::prelude::*;
use alolinux_core::eventlog::read_tail;
use gtk::glib;
use std::rc::Rc;

const MAX_LINES: usize = 1000;
/// Nome do widget da janela, para reaproveitar a que já está aberta.
const WINDOW_NAME: &str = "event-log";

/// Lê o arquivo em outra thread e preenche o texto, rolando até a linha mais recente.
fn load(view: &gtk::TextView) {
    let Some(path) = super::event_log_path() else {
        view.buffer()
            .set_text("Não há pasta de dados para o registro.");
        return;
    };
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let text = match read_tail(&path, MAX_LINES) {
            Ok(t) if t.is_empty() => "Nada registrado ainda.".to_string(),
            Ok(t) => t,
            Err(e) => format!("Não foi possível ler {}: {e}", path.display()),
        };
        let _ = tx.send_blocking(text);
    });
    let view = view.clone();
    glib::spawn_future_local(async move {
        let Ok(text) = rx.recv().await else { return };
        let buffer = view.buffer();
        buffer.set_text(&text);
        let mut end = buffer.end_iter();
        end.set_line_offset(0);
        let mark = buffer.create_mark(None, &end, true);
        // Espera o layout do texto antes de rolar.
        glib::idle_add_local_once(move || {
            view.scroll_to_mark(&mark, 0.0, true, 0.0, 1.0);
            view.buffer().delete_mark(&mark);
        });
    });
}

impl App {
    /// Janela própria (não um diálogo, que ficaria preso à largura da principal).
    pub(super) fn open_event_log(self: &Rc<Self>) {
        let open = self.app.windows();
        if let Some(window) = open.iter().find(|w| w.widget_name() == WINDOW_NAME) {
            window.present();
            return;
        }
        let view = gtk::TextView::builder()
            .editable(false)
            .cursor_visible(false)
            .monospace(true)
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(8)
            .bottom_margin(8)
            .left_margin(8)
            .right_margin(8)
            .build();
        let scroll = gtk::ScrolledWindow::builder()
            .child(&view)
            .vexpand(true)
            .hexpand(true)
            .build();

        let refresh = gtk::Button::from_icon_name("view-refresh-symbolic");
        refresh.set_tooltip_text(Some("Atualizar"));
        refresh.connect_clicked(glib::clone!(
            #[weak]
            view,
            move |_| load(&view)
        ));
        let copy = gtk::Button::from_icon_name("edit-copy-symbolic");
        copy.set_tooltip_text(Some("Copiar tudo"));
        let toasts = adw::ToastOverlay::new();
        copy.connect_clicked(glib::clone!(
            #[weak]
            view,
            #[weak]
            toasts,
            move |button| {
                let buffer = view.buffer();
                let (start, end) = buffer.bounds();
                button
                    .clipboard()
                    .set_text(&buffer.text(&start, &end, false));
                toasts.add_toast(adw::Toast::new("Registro copiado"));
            }
        ));

        let header = adw::HeaderBar::new();
        // O GNOME mostra só o "fechar" por padrão; aqui o maximizar é útil.
        header.set_decoration_layout(Some(":maximize,close"));
        header.pack_start(&refresh);
        header.pack_start(&copy);
        toasts.set_child(Some(&scroll));
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&toasts));
        // Sem `transient_for`: o GTK esconde o maximizar em janelas filhas.
        let window = adw::Window::builder()
            .title("Registro de eventos")
            .default_width(960)
            .default_height(680)
            .application(&self.app)
            .content(&toolbar)
            .build();
        window.set_widget_name(WINDOW_NAME);
        let keys = gtk::ShortcutController::new();
        for accel in ["Escape", "<Control>w"] {
            keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string(accel),
                Some(gtk::NamedAction::new("window.close")),
            ));
        }
        window.add_controller(keys);
        load(&view);
        window.present();
    }
}
