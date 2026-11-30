//! Qualidade da chamada na interface: indicador na tela de chamada e janela de detalhes com
//! gráfico. Só desenha o que o `QualityMonitor` (core) informa; não calcula nada.

use super::App;
use adw::prelude::*;
use alolinux_core::quality::MAX_POINTS;
use alolinux_core::{fmt_decimal, fmt_ms, wifi, CallId, QualityMonitor, Rating};
use gtk::glib;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

/// Menor teto do gráfico, para que oscilações pequenas não pareçam grandes.
const MIN_CEILING_MS: f64 = 50.0;

/// Classe CSS do indicador conforme a nota.
fn rating_class(r: Rating) -> &'static str {
    match r {
        Rating::Excellent | Rating::Good => "status-ok",
        Rating::Fair => "status-warn",
        Rating::Poor => "status-bad",
    }
}

/// Ícone de sinal conforme a nota.
fn rating_icon(r: Rating) -> &'static str {
    match r {
        Rating::Excellent => "network-cellular-signal-excellent-symbolic",
        Rating::Good => "network-cellular-signal-good-symbolic",
        Rating::Fair => "network-cellular-signal-ok-symbolic",
        Rating::Poor => "network-cellular-signal-weak-symbolic",
    }
}

impl App {
    /// Atualiza o botão de qualidade da tela de chamada (some antes da primeira leitura).
    pub(super) fn render_quality(&self) {
        let button = &self.w.quality_button;
        let m = self.model.borrow();
        let line = m
            .current()
            .filter(|c| c.is_connected())
            .and_then(|c| m.quality(c.id))
            .and_then(|q| Some((q.headline()?, q.rating()?)));
        drop(m);
        let Some((text, rating)) = line else {
            button.set_visible(false);
            return;
        };
        button.set_visible(true);
        // Só o ícone (a barra é estreita); o texto completo vai na dica.
        button.set_icon_name(rating_icon(rating));
        button.set_tooltip_text(Some(&format!("{text}. Clique para ver os detalhes.")));
        for c in ["status-ok", "status-warn", "status-bad"] {
            button.remove_css_class(c);
        }
        button.add_css_class(rating_class(rating));
    }

    /// Abre os detalhes da chamada em foco.
    pub(super) fn show_current_quality(self: &Rc<Self>) {
        let id = self.model.borrow().current().map(|c| c.id);
        if let Some(id) = id {
            self.show_quality(id);
        }
    }

    /// Janela com gráfico, resumo e o aviso do Wi-Fi.
    fn show_quality(self: &Rc<Self>, call_id: CallId) {
        let peer = self
            .model
            .borrow()
            .calls
            .iter()
            .find(|c| c.id == call_id)
            .map(|c| self.call_name(c))
            .unwrap_or_default();

        // --- gráfico
        let graph = gtk::DrawingArea::builder()
            .content_height(160)
            .css_classes(["accent"]) // a cor do traço vem do tema
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .build();
        let weak = Rc::downgrade(self);
        graph.set_draw_func(move |area, cr, w, h| {
            let Some(app) = weak.upgrade() else { return };
            let m = app.model.borrow();
            let Some(q) = m.quality(call_id).or_else(|| m.last_ended_quality(call_id)) else {
                return;
            };
            draw(cr, &area.color(), f64::from(w), f64::from(h), q);
        });
        let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
        frame.add_css_class("card");
        frame.append(&graph);
        let scale = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .css_classes(["caption", "dim-label"])
            .build();
        let legend = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .use_markup(true)
            .label(
                "<span foreground=\"#3584e4\">━</span> latência (ida e volta)   \
                 <span foreground=\"#e5a50a\">━</span> jitter   \
                 <span foreground=\"#e01b24\">▎</span> perda de pacotes",
            )
            .css_classes(["caption"])
            .build();
        let chart = gtk::Box::new(gtk::Orientation::Vertical, 6);
        chart.append(&frame);
        chart.append(&legend);
        chart.append(&scale);

        // --- resumo
        let summary = adw::PreferencesGroup::builder().title("Resumo").build();
        let row = |title: &str| {
            let value = gtk::Label::builder()
                .selectable(true)
                .css_classes(["numeric"])
                .build();
            let row = adw::ActionRow::builder().title(title).build();
            row.add_suffix(&value);
            summary.add(&row);
            value
        };
        let values = [
            row("Situação (últimos 30 s)"),
            row("Latência atual"),
            row("Latência média"),
            row("Menor e maior"),
            row("Jitter médio e máximo"),
            row("Perda de pacotes"),
            row("Nota (MOS)"),
            row("Codec"),
            row("Criptografia"),
        ];
        let note = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .css_classes(["caption", "dim-label"])
            .label(
                "A latência vem dos relatórios RTCP do outro lado e só aparece depois de \
                 alguns segundos. A nota (MOS, de 1 a 4,5) é uma estimativa a partir do atraso e \
                 da perda de pacotes; o jitter do primeiro instante é descartado.",
            )
            .build();

        // --- Wi-Fi (preenchido por uma verificação em outra thread)
        let wifi_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
        wifi_box.set_visible(false);

        let body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(18)
            .margin_top(18)
            .margin_bottom(18)
            .margin_start(18)
            .margin_end(18)
            .build();
        body.append(&chart);
        body.append(&summary);
        body.append(&wifi_box);
        body.append(&note);
        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&body)
            .build();
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(
            &adw::HeaderBar::builder()
                .title_widget(&adw::WindowTitle::new("Qualidade da chamada", &peer))
                .build(),
        );
        toolbar.set_content(Some(&scroll));
        let dialog = adw::Dialog::builder()
            .content_width(520)
            .content_height(680)
            .child(&toolbar)
            .build();

        // O Wi-Fi é consultado fora da thread da interface (roda `ip`, `iw`, `nmcli`).
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = tx.send_blocking(wifi::check());
        });
        {
            let wifi_box = wifi_box.clone();
            glib::spawn_future_local(async move {
                if let Ok(Some(ps)) = rx.recv().await {
                    fill_wifi(&wifi_box, &ps);
                    wifi_box.set_visible(true);
                }
            });
        }

        let weak = Rc::downgrade(self);
        let refresh = move || {
            let Some(app) = weak.upgrade() else { return };
            let m = app.model.borrow();
            let Some(q) = m.quality(call_id).or_else(|| m.last_ended_quality(call_id)) else {
                return;
            };
            for (label, text) in values.iter().zip(texts(q)) {
                label.set_label(&text);
            }
            scale.set_label(&format!(
                "Últimos 5 minutos. Escala de 0 a {}.",
                fmt_ms(ceiling(q))
            ));
            graph.queue_draw();
        };
        refresh();
        let timer = glib::timeout_add_local(Duration::from_secs(1), move || {
            refresh();
            glib::ControlFlow::Continue
        });
        let timer = RefCell::new(Some(timer));
        dialog.connect_closed(move |_| {
            if let Some(t) = timer.take() {
                t.remove();
            }
        });
        dialog.present(Some(&self.w.window));
    }
}

/// Aviso e comandos para desligar a economia de energia do Wi-Fi.
fn fill_wifi(parent: &gtk::Box, ps: &wifi::PowerSave) {
    let title = gtk::Label::builder()
        .label("Economia de energia do Wi-Fi ligada")
        .xalign(0.0)
        .css_classes(["heading"])
        .build();
    let text = gtk::Label::builder()
        .label(
            "Com ela ligada, o rádio cochila quando há pouco tráfego, e a voz pode chegar \
             picotada ou com atraso. Para desligar, rode no terminal (a bateria dura um pouco \
             menos).",
        )
        .xalign(0.0)
        .wrap(true)
        .build();
    parent.append(&title);
    parent.append(&text);
    parent.append(&command_row(
        "Agora, até reconectar o Wi-Fi",
        &ps.temporary_command(),
    ));
    if let Some(permanent) = ps.permanent_command() {
        parent.append(&command_row(
            "Sempre nesta rede, a partir da próxima conexão",
            &permanent,
        ));
    }
}

/// Um comando para copiar, com um título.
fn command_row(title: &str, command: &str) -> gtk::Box {
    let label = gtk::Label::builder()
        .label(title)
        .xalign(0.0)
        .wrap(true)
        .css_classes(["dim-label"])
        .build();
    let code = gtk::Label::builder()
        .label(command)
        .xalign(0.0)
        .hexpand(true)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .selectable(true)
        .css_classes(["monospace"])
        .build();
    let copy = gtk::Button::builder()
        .icon_name("edit-copy-symbolic")
        .tooltip_text("Copiar o comando")
        .valign(gtk::Align::Center)
        .css_classes(["flat"])
        .build();
    let command = command.to_string();
    copy.connect_clicked(move |b| b.clipboard().set_text(&command));
    let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    line.append(&code);
    line.append(&copy);
    let out = gtk::Box::new(gtk::Orientation::Vertical, 4);
    out.append(&label);
    out.append(&line);
    out
}

/// Valores do resumo, na ordem das linhas.
fn texts(q: &QualityMonitor) -> [String; 9] {
    let dash = || "—".to_string();
    let last = q.last();
    let summary = q.summary();
    let rating = q
        .rating()
        .map(|r| r.label().to_string())
        .unwrap_or_else(dash);
    let current = last.and_then(|p| p.rtt_ms).map(fmt_ms).unwrap_or_else(dash);
    let avg = summary
        .and_then(|s| s.rtt_avg_ms)
        .map(fmt_ms)
        .unwrap_or_else(dash);
    let range = summary
        .and_then(|s| Some((s.rtt_min_ms?, s.rtt_max_ms?)))
        .map(|(a, b)| format!("{} e {}", fmt_ms(a), fmt_ms(b)))
        .unwrap_or_else(dash);
    let jitter = summary
        .map(|s| format!("{} e {}", fmt_ms(s.jitter_avg_ms), fmt_ms(s.jitter_max_ms)))
        .unwrap_or_else(dash);
    let loss = summary
        .map(|s| format!("{} %", fmt_decimal(s.loss_pct)))
        .unwrap_or_else(dash);
    let mos = summary.map(|s| fmt_decimal(s.mos_avg)).unwrap_or_else(dash);
    [
        rating,
        current,
        avg,
        range,
        jitter,
        loss,
        mos,
        q.codec().map(str::to_string).unwrap_or_else(dash),
        q.srtp().map(str::to_string).unwrap_or_else(|| "não".into()),
    ]
}

/// Valor do alto do gráfico: o maior ponto (latência ou jitter), arredondado para cima.
fn ceiling(q: &QualityMonitor) -> f64 {
    let max = q
        .points()
        .flat_map(|p| [p.rtt_ms.unwrap_or(0.0), p.jitter_ms])
        .fold(MIN_CEILING_MS, f64::max);
    (max / MIN_CEILING_MS).ceil() * MIN_CEILING_MS
}

/// Linhas de latência e jitter, e uma barra vermelha onde houve perda. O instante atual fica
/// na borda direita.
fn draw(cr: &gtk::cairo::Context, color: &gtk::gdk::RGBA, w: f64, h: f64, q: &QualityMonitor) {
    let (r, g, b) = (
        f64::from(color.red()),
        f64::from(color.green()),
        f64::from(color.blue()),
    );
    // Linhas de referência no alto, no meio e na base.
    cr.set_source_rgba(r, g, b, 0.2);
    cr.set_line_width(1.0);
    for part in [0.0, 0.5, 1.0] {
        let y = (h - 1.0) * part + 0.5;
        cr.move_to(0.0, y);
        cr.line_to(w, y);
    }
    let _ = cr.stroke();

    let top = ceiling(q);
    let step = w / (MAX_POINTS - 1) as f64;
    let start = MAX_POINTS - q.points().len();
    let y_of = |ms: f64| 1.0 + (h - 2.0) * (1.0 - (ms / top).min(1.0));

    // Perda: barra vermelha da base até uma altura proporcional (100 % = gráfico inteiro,
    // com um mínimo visível, já que 1 % de perda já merece atenção).
    cr.set_source_rgba(0.88, 0.11, 0.14, 0.75);
    cr.set_line_width(3.0);
    for (i, p) in q.points().enumerate() {
        if p.loss_pct <= 0.0 {
            continue;
        }
        let x = (start + i) as f64 * step;
        let bar = ((p.loss_pct / 100.0) * (h - 2.0)).max(8.0).min(h - 2.0);
        cr.move_to(x, h - 1.0);
        cr.line_to(x, h - 1.0 - bar);
    }
    let _ = cr.stroke();

    cr.set_line_width(2.0);
    cr.set_line_cap(gtk::cairo::LineCap::Round);
    cr.set_line_join(gtk::cairo::LineJoin::Round);
    // Jitter (laranja) e latência (a cor do tema), a latência por cima.
    for (is_rtt, (sr, sg, sb)) in [(false, (0.90, 0.65, 0.04)), (true, (r, g, b))] {
        cr.set_source_rgba(sr, sg, sb, 1.0);
        let mut running = false;
        for (i, p) in q.points().enumerate() {
            let value = if is_rtt { p.rtt_ms } else { Some(p.jitter_ms) };
            let Some(v) = value else {
                running = false;
                continue;
            };
            let (x, y) = ((start + i) as f64 * step, y_of(v));
            if !running {
                cr.move_to(x, y);
            }
            // Repetir o ponto inicial faz um trecho isolado aparecer.
            cr.line_to(x, y);
            running = true;
        }
        let _ = cr.stroke();
    }
}
