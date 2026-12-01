//! Janela "Plugins": lista, adicionar, remover, ligar e desligar. Nada aqui toca no disco:
//! os pedidos vão para a thread do `PluginHost` e a lista volta por [`PluginUpdate`].

use super::{App, Notice};
use adw::prelude::*;
use alolinux_core::plugins::{PluginInfo, PluginStatus, PluginUpdate};
use alolinux_core::CallId;
use gtk::gio;
use std::rc::{Rc, Weak};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// A janela aberta; o grupo é trocado inteiro a cada atualização da lista.
pub(super) struct PluginsDialog {
    dialog: adw::Dialog,
    page: adw::PreferencesPage,
    group: Option<adw::PreferencesGroup>,
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn status_text(p: &PluginInfo) -> String {
    let status = match &p.status {
        PluginStatus::Disabled => "Desligado".to_string(),
        PluginStatus::Running => "Em execução".to_string(),
        PluginStatus::Failed(why) => {
            format!("Falhou: {why}\nRegistro: {}", p.log.display())
        }
    };
    [
        p.description.as_str(),
        &if p.version.is_empty() {
            status
        } else {
            format!("Versão {} • {status}", p.version)
        },
    ]
    .iter()
    .filter(|s| !s.is_empty())
    .copied()
    .collect::<Vec<_>>()
    .join("\n")
}

impl App {
    /// Repassa aos plugins o que mudou nas chamadas.
    pub(super) fn feed_plugins(&self, notices: &[Notice], declined: Option<CallId>) {
        let Some(host) = &self.plugins else { return };
        let events = self.call_feed.borrow_mut().observe(
            &self.model.borrow(),
            notices,
            declined,
            &self.username(),
            unix_now(),
        );
        for event in events {
            host.send(event);
        }
    }

    /// O programa vai sair: informa o fim das chamadas que estavam abertas.
    pub(super) fn finish_plugin_calls(&self) {
        let Some(host) = &self.plugins else { return };
        let events = self
            .call_feed
            .borrow_mut()
            .finish_all(Instant::now(), unix_now());
        for event in events {
            host.send(event);
        }
    }

    pub(super) fn on_plugin_update(self: &Rc<Self>, update: PluginUpdate) {
        match update {
            PluginUpdate::List(list) => {
                *self.plugin_list.borrow_mut() = list;
                self.render_plugins();
            }
            PluginUpdate::Error(text) => {
                // Com a janela de plugins aberta, o aviso precisa ficar por cima dela.
                if self.plugins_dialog.borrow().is_some() {
                    let alert = adw::AlertDialog::new(Some("Plugins"), Some(&text));
                    alert.add_response("ok", "Entendi");
                    alert.present(Some(&self.w.window));
                } else {
                    self.toast(&text);
                }
            }
        }
    }

    pub(super) fn open_plugins(self: &Rc<Self>) {
        if let Some(d) = self.plugins_dialog.borrow().as_ref() {
            d.dialog.present(Some(&self.w.window));
            return;
        }
        let Some(host) = &self.plugins else {
            self.toast("Não foi possível determinar a pasta de plugins");
            return;
        };
        let add = gtk::Button::with_label("Adicionar…");
        add.set_tooltip_text(Some("Escolher a pasta de um plugin"));
        let weak = Rc::downgrade(self);
        add.connect_clicked(move |_| {
            if let Some(a) = weak.upgrade() {
                a.choose_plugin();
            }
        });
        let header = adw::HeaderBar::new();
        header.pack_start(&add);
        let page = adw::PreferencesPage::new();
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&page));
        let dialog = adw::Dialog::builder()
            .title("Plugins")
            .content_width(420)
            .content_height(480)
            .child(&toolbar)
            .build();
        let weak = Rc::downgrade(self);
        dialog.connect_closed(move |_| {
            if let Some(a) = weak.upgrade() {
                a.plugins_dialog.borrow_mut().take();
            }
        });
        dialog.present(Some(&self.w.window));
        *self.plugins_dialog.borrow_mut() = Some(PluginsDialog {
            dialog,
            page,
            group: None,
        });
        self.render_plugins();
        host.refresh(); // pega o que foi copiado à mão para a pasta
    }

    fn choose_plugin(self: &Rc<Self>) {
        let chooser = gtk::FileDialog::builder()
            .title("Pasta do plugin")
            .accept_label("Adicionar")
            .modal(true)
            .build();
        let weak = Rc::downgrade(self);
        chooser.select_folder(
            Some(&self.w.window),
            gio::Cancellable::NONE,
            move |result| {
                let (Ok(folder), Some(a)) = (result, weak.upgrade()) else {
                    return; // cancelado
                };
                match (folder.path(), &a.plugins) {
                    (Some(path), Some(host)) => host.install(path),
                    _ => a.toast("Escolha uma pasta deste computador"),
                }
            },
        );
    }

    fn render_plugins(self: &Rc<Self>) {
        let mut slot = self.plugins_dialog.borrow_mut();
        let Some(d) = slot.as_mut() else { return };
        if let Some(old) = d.group.take() {
            d.page.remove(&old);
        }
        let group = adw::PreferencesGroup::builder()
            .description(
                "Plugins são programas que recebem os dados das suas ligações e rodam com as \
                 suas permissões. Adicione apenas os de confiança. Um plugin novo entra desligado.",
            )
            .build();
        let list = self.plugin_list.borrow();
        if list.is_empty() {
            group.add(
                &adw::ActionRow::builder()
                    .title("Nenhum plugin instalado")
                    .build(),
            );
        }
        for p in list.iter() {
            group.add(&plugin_row(Rc::downgrade(self), p));
        }
        d.page.add(&group);
        d.group = Some(group);
    }

    fn confirm_plugin_removal(self: &Rc<Self>, id: String, name: &str) {
        let alert = adw::AlertDialog::new(
            Some("Remover plugin?"),
            Some(&format!(
                "\"{name}\" será desligado e apagado. Os arquivos que ele gravou são mantidos."
            )),
        );
        alert.add_responses(&[("cancel", "Cancelar"), ("remove", "Remover")]);
        alert.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        alert.set_close_response("cancel");
        let weak = Rc::downgrade(self);
        alert.connect_response(None, move |_, response| {
            if response != "remove" {
                return;
            }
            if let Some(host) = weak.upgrade().as_ref().and_then(|a| a.plugins.as_ref()) {
                host.remove(&id);
            }
        });
        alert.present(Some(&self.w.window));
    }
}

fn plugin_row(app: Weak<App>, p: &PluginInfo) -> adw::ActionRow {
    // Textos do manifesto não são marcação.
    let row = adw::ActionRow::builder().use_markup(false).build();
    row.set_title(&p.name);
    row.set_subtitle(&status_text(p));
    row.set_subtitle_lines(0);

    let switch = gtk::Switch::builder()
        .active(p.enabled)
        .valign(gtk::Align::Center)
        .tooltip_text("Ligar ou desligar")
        .build();
    let (weak, id) = (app.clone(), p.id.clone());
    switch.connect_active_notify(move |s| {
        if let Some(host) = weak.upgrade().as_ref().and_then(|a| a.plugins.as_ref()) {
            host.set_enabled(&id, s.is_active());
        }
    });
    let remove = gtk::Button::builder()
        .icon_name("user-trash-symbolic")
        .valign(gtk::Align::Center)
        .tooltip_text("Remover plugin")
        .css_classes(["flat"])
        .build();
    let (id, name) = (p.id.clone(), p.name.clone());
    remove.connect_clicked(move |_| {
        if let Some(a) = app.upgrade() {
            a.confirm_plugin_removal(id.clone(), &name);
        }
    });
    row.add_suffix(&switch);
    row.add_suffix(&remove);
    row
}
