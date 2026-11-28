//! Super AloLinux: softphone SIP (GTK4 + libadwaita).

mod app;

use adw::prelude::*;
use alolinux_core::config::{self, Config};
use alolinux_core::SessionOptions;
use clap::Parser;
use std::cell::RefCell;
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
}

fn main() -> gtk::glib::ExitCode {
    let args = Args::parse();
    let path = args.config.clone().or_else(config::default_path);
    let loaded = match &path {
        Some(p) => Config::load(p).map_err(|e| e.to_string()),
        None => Err("não foi possível determinar o caminho da configuração".to_string()),
    };
    let opts = SessionOptions {
        log_level: 1 + args.verbose.min(4) as u32,
        null_audio: args.null_audio,
        ..Default::default()
    };

    adw::init().expect("falha ao iniciar o libadwaita");
    let application = adw::Application::builder().application_id(APP_ID).build();

    // O App (e com ele o Backend) precisa viver até depois do `run`, para o PJSIP
    // cancelar o registro e encerrar com calma.
    let holder: Rc<RefCell<Option<Rc<app::App>>>> = Rc::new(RefCell::new(None));
    {
        let holder = holder.clone();
        application.connect_activate(move |application| {
            if let Some(existing) = holder.borrow().as_ref() {
                existing.present();
                return;
            }
            let app = app::App::new(application, loaded.clone(), path.clone(), opts.clone());
            app.present();
            *holder.borrow_mut() = Some(app);
        });
    }
    // Os argumentos já foram tratados pelo clap.
    let code = application.run_with_args::<&str>(&[]);
    holder.borrow_mut().take();
    code
}
