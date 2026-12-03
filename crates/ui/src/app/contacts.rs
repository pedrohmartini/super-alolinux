//! Abas Favoritos e Contatos e o formulário de contato. As regras (validação, busca,
//! comparação de números) ficam no `core::contacts`.

use super::{action_button, clear_list, list_page, list_row, App};
use adw::prelude::*;
use alolinux_core::contacts::{self, normalize, Contact, Contacts, NumberKind, PhoneNumber};
use alolinux_core::{store, BuddyState, Command};
use gtk::{gio, glib};
use std::cell::RefCell;
use std::path::Path;
use std::rc::{Rc, Weak};

/// Lê o cadastro (e converte os favoritos antigos). Disco local, poucos KB.
pub(super) fn load(path: Option<&Path>) -> (Contacts, Option<String>) {
    match path.map(contacts::open) {
        Some(Ok(c)) => (c, None),
        Some(Err(e)) => (Contacts::default(), Some(e)),
        None => (Contacts::default(), None),
    }
}

/// Uma linha de número no formulário.
#[derive(Clone)]
struct NumberRow {
    row: adw::EntryRow,
    kind: gtk::DropDown,
    up: gtk::Button,
}

#[derive(Clone)]
struct NumberList {
    group: adw::PreferencesGroup,
    rows: Rc<RefCell<Vec<NumberRow>>>,
}

impl NumberList {
    fn add(&self, number: &PhoneNumber) {
        let labels: Vec<&str> = NumberKind::ALL.iter().map(|k| k.label()).collect();
        let kind = gtk::DropDown::from_strings(&labels);
        kind.set_selected(
            NumberKind::ALL
                .iter()
                .position(|k| *k == number.kind)
                .unwrap_or(0) as u32,
        );
        kind.set_valign(gtk::Align::Center);
        kind.add_css_class("flat");
        let row = adw::EntryRow::builder()
            .title("Número")
            .input_purpose(gtk::InputPurpose::Phone)
            .activates_default(true)
            .build();
        row.set_text(&number.number);
        row.add_prefix(&kind);

        let up = row_button(
            "go-up-symbolic",
            "Mover para cima (o primeiro é o principal)",
        );
        let remove = row_button("user-trash-symbolic", "Remover número");
        row.add_suffix(&up);
        row.add_suffix(&remove);
        // Referências fracas: os botões ficam dentro das linhas que a lista guarda.
        for (button, action) in [
            (up.clone(), Self::move_up as fn(&NumberList, &adw::EntryRow)),
            (remove, Self::remove),
        ] {
            let group = self.group.downgrade();
            let rows = Rc::downgrade(&self.rows);
            let row = row.downgrade();
            button.connect_clicked(move |_| {
                if let (Some(group), Some(rows), Some(row)) =
                    (group.upgrade(), Weak::upgrade(&rows), row.upgrade())
                {
                    action(&NumberList { group, rows }, &row);
                }
            });
        }
        self.group.add(&row);
        self.rows.borrow_mut().push(NumberRow { row, kind, up });
        self.update_buttons();
    }

    /// O primeiro número não tem para onde subir.
    fn update_buttons(&self) {
        for (i, r) in self.rows.borrow().iter().enumerate() {
            r.up.set_sensitive(i > 0);
        }
    }

    fn position(&self, row: &adw::EntryRow) -> Option<usize> {
        self.rows.borrow().iter().position(|r| &r.row == row)
    }

    fn move_up(&self, row: &adw::EntryRow) {
        let Some(i) = self.position(row).filter(|i| *i > 0) else {
            return;
        };
        self.rows.borrow_mut().swap(i - 1, i);
        // O grupo não reordena: retira as linhas e recoloca na ordem nova.
        let rows = self.rows.borrow().clone();
        for r in &rows {
            self.group.remove(&r.row);
        }
        for r in &rows {
            self.group.add(&r.row);
        }
        self.update_buttons();
    }

    fn remove(&self, row: &adw::EntryRow) {
        if let Some(i) = self.position(row) {
            self.rows.borrow_mut().remove(i);
            self.group.remove(row);
            self.update_buttons();
        }
    }

    fn numbers(&self) -> Vec<PhoneNumber> {
        self.rows
            .borrow()
            .iter()
            .map(|r| PhoneNumber {
                kind: NumberKind::ALL
                    .get(r.kind.selected() as usize)
                    .copied()
                    .unwrap_or_default(),
                number: r.row.text().to_string(),
            })
            .collect()
    }
}

fn row_button(icon: &str, tip: &str) -> gtk::Button {
    let b = gtk::Button::builder()
        .icon_name(icon)
        .tooltip_text(tip)
        .valign(gtk::Align::Center)
        .build();
    b.add_css_class("flat");
    b
}

/// Texto e classe CSS do estado de um ramal.
fn buddy_look(state: Option<BuddyState>) -> (&'static str, &'static str) {
    match state {
        Some(BuddyState::Idle) => ("success", "Livre"),
        Some(BuddyState::Ringing) => ("warning", "Tocando"),
        Some(BuddyState::Busy) => ("error", "Em chamada"),
        Some(BuddyState::Unknown) | None => ("dim-label", ""),
    }
}

/// Botão de ligar. Com um número, liga direto; com mais de um, abre uma lista para escolher
/// para qual ligar (o estado do ramal aparece ao lado, quando se sabe).
fn add_call_buttons(
    row: &adw::ActionRow,
    contact: &Contact,
    state_of: impl Fn(&PhoneNumber) -> &'static str,
) {
    let Some(primary) = contact.primary() else {
        return;
    };
    if contact.numbers.len() < 2 {
        row.add_suffix(&action_button(
            "call-start-symbolic",
            &format!("Ligar para {}", primary.number),
            "app.call-number",
            &normalize(&primary.number),
        ));
        return;
    }
    let numbers = gio::Menu::new();
    for n in &contact.numbers {
        let mut label = format!("{} • {}", n.kind.label(), n.number);
        let state = state_of(n);
        if !state.is_empty() {
            label += &format!(" • {state}");
        }
        // No menu, "_" marcaria um atalho de teclado.
        let item = gio::MenuItem::new(Some(&label.replace('_', "__")), None);
        item.set_action_and_target_value(
            Some("app.call-number"),
            Some(&normalize(&n.number).to_variant()),
        );
        numbers.append_item(&item);
    }
    let menu = gio::Menu::new();
    menu.append_section(
        Some(&format!("Ligar para {}", contact.name).replace('_', "__")),
        &numbers,
    );
    let button = gtk::MenuButton::builder()
        .icon_name("call-start-symbolic")
        .menu_model(&menu)
        .tooltip_text(format!("Ligar ({} números)", contact.numbers.len()))
        .valign(gtk::Align::Center)
        .build();
    button.add_css_class("flat");
    // A lista abre para dentro da janela.
    if let Some(popover) = button.popover() {
        popover.set_halign(gtk::Align::End);
    }
    row.add_suffix(&button);
}

/// Linha de contato: clicar abre o formulário.
fn contact_row(contact: &Contact, subtitle: &str) -> adw::ActionRow {
    let row = list_row(&contact.name, subtitle);
    row.set_activatable(true);
    row.set_action_target_value(Some(&contact.id.to_string().to_variant()));
    row.set_action_name(Some("app.edit-contact"));
    row
}

fn star_button(contact: &Contact) -> gtk::Button {
    let (icon, tip) = if contact.favorite {
        ("starred-symbolic", "Remover dos favoritos")
    } else {
        ("non-starred-symbolic", "Adicionar aos favoritos")
    };
    action_button(
        icon,
        tip,
        "app.toggle-contact-favorite",
        &contact.id.to_string(),
    )
}

/// Quantas sugestões a tela de discagem mostra.
const MAX_SUGGESTIONS: usize = 3;

impl App {
    /// Sugestões sob medida para o texto do campo de discagem: clicar preenche o número, o
    /// botão liga.
    pub(super) fn render_suggestions(&self) {
        let list = &self.w.suggestions;
        clear_list(list);
        let query = self.w.entry.text();
        let contacts = self.contacts.borrow();
        let found = contacts.suggest(&query, MAX_SUGGESTIONS);
        list.set_visible(!found.is_empty());
        for (c, n) in found {
            let number = normalize(&n.number);
            let row = list_row(&c.name, &format!("{} {}", n.kind.label(), n.number));
            row.set_activatable(true);
            row.set_action_target_value(Some(&number.to_variant()));
            row.set_action_name(Some("app.fill-number"));
            row.add_suffix(&action_button(
                "call-start-symbolic",
                "Ligar",
                "app.call-number",
                &number,
            ));
            list.append(&row);
        }
    }

    pub(super) fn render_favorites(&self) {
        let list = &self.w.favorites_list;
        clear_list(list);
        let model = self.model.borrow();
        let state_of = |n: &PhoneNumber| match n.kind {
            NumberKind::Extension => buddy_look(model.buddy_state(&normalize(&n.number))).1,
            _ => "",
        };
        for c in self.contacts.borrow().favorites() {
            let Some(primary) = c.primary() else { continue };
            let mut subtitle = format!("{} {}", primary.kind.label(), primary.number);
            let mut css = "dim-label";
            if let Some(ext) = c.extension() {
                let (class, text) = buddy_look(model.buddy_state(&normalize(&ext.number)));
                css = class;
                if !text.is_empty() {
                    subtitle += &if ext == primary {
                        format!(" • {text}")
                    } else {
                        format!(" • ramal: {text}")
                    };
                }
            }
            let row = contact_row(c, &subtitle);
            let dot = gtk::Image::from_icon_name("media-record-symbolic");
            dot.add_css_class(css);
            row.add_prefix(&dot);
            row.add_suffix(&star_button(c));
            add_call_buttons(&row, c, state_of);
            list.append(&row);
        }
    }

    pub(super) fn render_contacts(&self) {
        let list = &self.w.contacts_list;
        clear_list(list);
        if let Some(e) = &self.contacts_error {
            let row = list_row("Não foi possível ler os contatos", e);
            row.add_css_class("error");
            list.append(&row);
            return;
        }
        let query = self.w.contacts_search.text();
        for c in self.contacts.borrow().search(&query) {
            let mut parts = Vec::new();
            if !c.company.is_empty() {
                parts.push(c.company.clone());
            }
            if let Some(n) = c.primary() {
                parts.push(format!("{} {}", n.kind.label(), n.number));
            }
            let row = contact_row(c, &parts.join(" • "));
            row.add_suffix(&star_button(c));
            add_call_buttons(&row, c, |_| "");
            list.append(&row);
        }
    }

    /// Pede ao backend para monitorar (BLF) exatamente os ramais dos favoritos.
    pub(super) fn sync_watch(&self) {
        let numbers = self.contacts.borrow().watched_numbers();
        self.send(Command::Watch(numbers));
    }

    /// Falso (com aviso) quando o cadastro não foi lido e não pode ser alterado.
    fn contacts_writable(&self) -> bool {
        if self.contacts_error.is_some() {
            self.toast("Os contatos não foram lidos. Corrija o arquivo e reabra o programa.");
        }
        self.contacts_error.is_none()
    }

    // Arquivo pequeno: gravar na thread da interface leva microssegundos.
    fn contacts_changed(&self) {
        if let Some(p) = &self.contacts_path {
            if let Err(e) = store::save(p, &*self.contacts.borrow()) {
                self.toast(&format!("Não foi possível gravar os contatos: {e}"));
            }
        }
        self.sync_watch();
        self.render_lists();
        self.render(); // a chamada em andamento passa a mostrar o nome novo
    }

    pub(super) fn toggle_contact_favorite(self: &Rc<Self>, id: &str) {
        if !self.contacts_writable() {
            return;
        }
        let Ok(id) = id.parse() else { return };
        let Some(favorite) = self.contacts.borrow().get(id).map(|c| c.favorite) else {
            return;
        };
        self.contacts.borrow_mut().set_favorite(id, !favorite);
        self.contacts_changed();
    }

    /// Estrela do histórico: marca o contato do número; sem contato, abre o cadastro
    /// já preenchido e marcado como favorito.
    pub(super) fn toggle_favorite(self: &Rc<Self>, number: &str) {
        let id = self.contacts.borrow().find_by_number(number).map(|c| c.id);
        if let Some(id) = id {
            self.toggle_contact_favorite(&id.to_string());
            return;
        }
        self.contact_dialog(self.unknown_contact(number, true));
    }

    /// Cadastro de um número do histórico, com o nome que o PBX enviou (se houver).
    fn unknown_contact(&self, number: &str, favorite: bool) -> Contact {
        let name = self
            .history
            .borrow()
            .entries
            .iter()
            .find(|e| e.number == number)
            .map(|e| e.peer.clone())
            .filter(|peer| peer != number)
            .unwrap_or_default();
        Contact {
            name,
            favorite,
            numbers: vec![PhoneNumber {
                kind: NumberKind::guess(number),
                number: number.to_string(),
            }],
            ..Contact::default()
        }
    }

    /// "Salvar contato" em Recentes: criar um novo ou juntar o número a um existente.
    pub(super) fn save_number_dialog(self: &Rc<Self>, number: &str) {
        if !self.contacts_writable() {
            return;
        }
        if self.contacts.borrow().entries.is_empty() {
            self.contact_dialog(self.unknown_contact(number, false));
            return;
        }
        let dialog = adw::Dialog::builder()
            .title("Salvar contato")
            .content_width(400)
            .content_height(560)
            .build();
        let new = gtk::Button::with_label("Criar novo contato");
        new.add_css_class("suggested-action");
        new.add_css_class("pill");
        new.set_halign(gtk::Align::Center);
        let hint = gtk::Label::builder()
            .label(format!("Ou adicione {number} a um contato:"))
            .wrap(true)
            .xalign(0.0)
            .build();
        let search = gtk::SearchEntry::builder()
            .placeholder_text("Buscar")
            .build();
        let list = gtk::ListBox::new();
        let page = list_page(None, &list, "Nenhum contato encontrado");
        let top = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_top(12)
            .margin_start(12)
            .margin_end(12)
            .build();
        top.append(&new);
        top.append(&hint);
        top.append(&search);
        let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
        content.append(&top);
        content.append(&page);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&adw::HeaderBar::new());
        toolbar.set_content(Some(&content));
        dialog.set_child(Some(&toolbar));

        let weak = Rc::downgrade(self);
        let weak_dialog = dialog.downgrade();
        let target = number.to_string();
        new.connect_clicked(move |_| {
            if let (Some(a), Some(d)) = (weak.upgrade(), weak_dialog.upgrade()) {
                d.close();
                a.contact_dialog(a.unknown_contact(&target, false));
            }
        });

        let fill = {
            let weak = Rc::downgrade(self);
            let weak_dialog = dialog.downgrade();
            let weak_list = list.downgrade();
            let number = number.to_string();
            move |query: &str| {
                let (Some(a), Some(list)) = (weak.upgrade(), weak_list.upgrade()) else {
                    return;
                };
                clear_list(&list);
                for c in a.contacts.borrow().search(query) {
                    let subtitle = c
                        .primary()
                        .map_or_else(String::new, |n| format!("{} {}", n.kind.label(), n.number));
                    let row = list_row(&c.name, &subtitle);
                    row.set_activatable(true);
                    let weak = weak.clone();
                    let weak_dialog = weak_dialog.clone();
                    let number = number.clone();
                    let contact = c.clone();
                    row.connect_activated(move |_| {
                        if let (Some(a), Some(d)) = (weak.upgrade(), weak_dialog.upgrade()) {
                            d.close();
                            // Abre o formulário para conferir o rótulo antes de gravar.
                            let mut edited = contact.clone();
                            edited.numbers.push(PhoneNumber {
                                kind: NumberKind::guess(&number),
                                number: number.clone(),
                            });
                            a.contact_dialog(edited);
                        }
                    });
                    list.append(&row);
                }
            }
        };
        fill("");
        search.connect_search_changed(move |s| fill(&s.text()));
        dialog.present(Some(&self.w.window));
    }

    pub(super) fn new_contact(self: &Rc<Self>) {
        self.contact_dialog(Contact {
            numbers: vec![PhoneNumber::default()],
            ..Contact::default()
        });
    }

    pub(super) fn edit_contact(self: &Rc<Self>, id: &str) {
        let contact = id
            .parse()
            .ok()
            .and_then(|id| self.contacts.borrow().get(id).cloned());
        if let Some(c) = contact {
            self.contact_dialog(c);
        }
    }

    /// Formulário de contato novo (`id` 0) ou existente.
    fn contact_dialog(self: &Rc<Self>, contact: Contact) {
        if !self.contacts_writable() {
            return;
        }
        let id = contact.id;
        let name = adw::EntryRow::builder()
            .title("Nome")
            .activates_default(true)
            .build();
        name.set_text(&contact.name);
        let company = adw::EntryRow::builder()
            .title("Empresa ou setor (opcional)")
            .activates_default(true)
            .build();
        company.set_text(&contact.company);
        let favorite = adw::SwitchRow::builder()
            .title("Favorito")
            .active(contact.favorite)
            .build();
        let who = adw::PreferencesGroup::new();
        who.add(&name);
        who.add(&company);
        who.add(&favorite);

        let numbers = NumberList {
            group: adw::PreferencesGroup::builder().title("Números").build(),
            rows: Rc::default(),
        };
        let add = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text("Adicionar número")
            .build();
        add.add_css_class("flat");
        numbers.group.set_header_suffix(Some(&add));
        for n in &contact.numbers {
            numbers.add(n);
        }
        {
            let numbers = numbers.clone();
            add.connect_clicked(move |_| {
                numbers.add(&PhoneNumber {
                    kind: NumberKind::Mobile,
                    number: String::new(),
                });
                if let Some(last) = numbers.rows.borrow().last() {
                    last.row.grab_focus();
                }
            });
        }

        let page = adw::PreferencesPage::new();
        page.add(&who);
        page.add(&numbers.group);

        let delete = (id != 0).then(|| {
            let b = gtk::Button::builder()
                .label("Excluir contato")
                .halign(gtk::Align::Center)
                .build();
            b.add_css_class("destructive-action");
            b.add_css_class("pill");
            let group = adw::PreferencesGroup::new();
            group.add(&b);
            page.add(&group);
            b
        });

        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&page));
        let cancel = gtk::Button::with_label("Cancelar");
        let save = gtk::Button::with_label("Salvar");
        save.add_css_class("suggested-action");
        let header = adw::HeaderBar::new();
        header.set_show_start_title_buttons(false);
        header.set_show_end_title_buttons(false);
        header.pack_start(&cancel);
        header.pack_end(&save);
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&toasts));
        let dialog = adw::Dialog::builder()
            .title(if id == 0 { "Novo contato" } else { "Contato" })
            .content_width(400)
            .content_height(640)
            .child(&toolbar)
            .default_widget(&save)
            .build();

        let weak_dialog = dialog.downgrade();
        cancel.connect_clicked(move |_| {
            if let Some(d) = weak_dialog.upgrade() {
                d.close();
            }
        });

        let weak = Rc::downgrade(self);
        let weak_dialog = dialog.downgrade();
        let weak_toasts = toasts.downgrade();
        let name_row = name.clone();
        save.connect_clicked(move |_| {
            let (Some(a), Some(d)) = (weak.upgrade(), weak_dialog.upgrade()) else {
                return;
            };
            let result = a.contacts.borrow_mut().upsert(Contact {
                id,
                name: name_row.text().to_string(),
                company: company.text().to_string(),
                favorite: favorite.is_active(),
                numbers: numbers.numbers(),
            });
            match result {
                Ok(_) => {
                    d.close();
                    a.contacts_changed();
                }
                Err(e) => {
                    if let Some(t) = weak_toasts.upgrade() {
                        t.add_toast(adw::Toast::new(&glib::markup_escape_text(&e.to_string())));
                    }
                }
            }
        });

        if let Some(delete) = delete {
            let weak = Rc::downgrade(self);
            let weak_dialog = dialog.downgrade();
            let who = contact.name.clone();
            delete.connect_clicked(move |_| {
                if let (Some(a), Some(d)) = (weak.upgrade(), weak_dialog.upgrade()) {
                    a.confirm_delete(&d, id, &who);
                }
            });
        }

        dialog.present(Some(&self.w.window));
        glib::idle_add_local_once(move || {
            name.grab_focus();
        });
    }

    fn confirm_delete(self: &Rc<Self>, editor: &adw::Dialog, id: u64, name: &str) {
        let confirm = adw::AlertDialog::new(Some("Excluir contato?"), Some(name));
        confirm.add_responses(&[("cancel", "Cancelar"), ("delete", "Excluir")]);
        confirm.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        confirm.set_close_response("cancel");
        let weak = Rc::downgrade(self);
        let weak_editor = editor.downgrade();
        confirm.connect_response(None, move |_, response| {
            if let (Some(a), "delete") = (weak.upgrade(), response) {
                if let Some(d) = weak_editor.upgrade() {
                    d.close();
                }
                a.contacts.borrow_mut().remove(id);
                a.contacts_changed();
            }
        });
        confirm.present(Some(editor));
    }
}
