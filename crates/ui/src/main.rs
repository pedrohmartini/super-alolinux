//! Super AloLinux: softphone SIP (GTK4 + libadwaita).

mod app;
mod background;
mod settings;

use adw::prelude::*;
use alolinux_core::config::{self, Config, ConfigError};
use alolinux_core::{EventLogConfig, SessionOptions};
use clap::Parser;
use gtk::gio;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

const APP_ID: &str = "io.github.pedrohmartini.SuperAloLinux";

#[derive(Parser)]
#[command(name = "super-alolinux", version, about = "Softphone SIP para FreePBX")]
struct Args {
    /// Arquivo de configuração (padrão: ~/.config/super-alolinux/config.toml)
    #[arg(short, long)]
    config: Option<PathBuf>,
    /// Mais detalhes dos logs do PJSIP (-v, -vv, -vvv)
    #[arg(short, long, action = clap::ArgAction::Count)]
    verbose: u8,
    /// Sem placa de som (para testes)
    #[arg(long)]
    null_audio: bool,
    /// Inicia escondido, só com o ícone da bandeja (usado no início com a sessão)
    #[arg(long)]
    background: bool,
    /// Links `tel:`/`sip:` a abrir (o desktop passa o link clicado aqui)
    #[arg(value_name = "LINK")]
    links: Vec<String>,
}

fn main() -> gtk::glib::ExitCode {
    let args = Args::parse();
    let path = args.config.clone().or_else(config::default_path);
    let startup = match &path {
        Some(p) => match Config::load(p) {
            Ok(c) => app::Startup::Ready(Box::new(c)),
            Err(ConfigError::Io(_, e)) if e.kind() == std::io::ErrorKind::NotFound => {
                app::Startup::Missing
            }
            Err(e) => app::Startup::Broken(format!("{e}\nArquivo: {}", p.display())),
        },
        None => app::Startup::Broken(
            "não foi possível determinar o caminho da configuração".to_string(),
        ),
    };
    let opts = SessionOptions {
        log_level: 1 + args.verbose.min(4) as u32,
        null_audio: args.null_audio,
        event_log: app::event_log_path().map(|path| EventLogConfig {
            path,
            clock: app::log_timestamp,
        }),
        ..Default::default()
    };

    adw::init().expect("falha ao iniciar o libadwaita");
    // Rodando direto do código-fonte, o ícone pode não estar instalado no sistema.
    #[cfg(debug_assertions)]
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::IconTheme::for_display(&display)
            .add_search_path(concat!(env!("CARGO_MANIFEST_DIR"), "/../../data/icons"));
    }
    let application = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_OPEN)
        .build();

    // O App (e com ele o Backend) precisa viver até depois do `run`, para o PJSIP
    // cancelar o registro e encerrar com calma.
    let holder: Rc<RefCell<Option<Rc<app::App>>>> = Rc::new(RefCell::new(None));
    // Cria a janela na primeira ativação; nas seguintes, só a traz para a frente.
    let ensure_app = {
        let holder = holder.clone();
        Rc::new(move |application: &adw::Application| -> Rc<app::App> {
            if let Some(existing) = holder.borrow().as_ref() {
                return existing.clone();
            }
            let app = app::App::new(application, startup.clone(), path.clone(), opts.clone());
            *holder.borrow_mut() = Some(app.clone());
            app
        })
    };
    {
        let ensure_app = ensure_app.clone();
        let hidden_start = Cell::new(args.background);
        let holder = holder.clone();
        application.connect_activate(move |application| {
            let first = holder.borrow().is_none();
            let app = ensure_app(application);
            // Só a primeira ativação pode ser escondida; abrir pelo menu depois mostra a janela.
            if first && hidden_start.replace(false) && app.can_start_hidden() {
                return;
            }
            app.present();
        });
    }
    // Links `tel:`/`sip:` (clique em número no navegador etc.): preenche o campo de discagem.
    // Não liga sozinho: um link de página web não deve iniciar uma chamada sem o usuário ver.
    application.connect_open(move |application, files, _| {
        let app = ensure_app(application);
        let target = files
            .iter()
            .find_map(|f| alolinux_core::uri::parse_dial_target(&f.uri()));
        match target {
            Some(t) => app.prefill_target(&t),
            None => app.present(),
        }
    });
    // O GApplication cuida de entregar os links à instância que já está aberta.
    let mut run_args = vec!["super-alolinux".to_string()];
    run_args.extend(args.links);
    let code = application.run_with_args(&run_args);
    holder.borrow_mut().take();
    code
}
