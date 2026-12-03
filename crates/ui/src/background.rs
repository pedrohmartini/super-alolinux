//! Segundo plano: ícone de bandeja e início com a sessão.
//!
//! Tudo aqui conversa por D-Bus, então roda em threads próprias e só devolve eventos por canal:
//! a thread da interface nunca espera por isso (ver CLAUDE.md).

use ksni::blocking::{Handle, TrayMethods};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// O que o usuário pediu pelo ícone da bandeja.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayEvent {
    /// Mostrar a janela, com o token de ativação que o painel mandou (se mandou).
    Show(Option<String>),
    /// Sair; o token também precisa ser usado (ver `App::quit_activated`).
    Quit(Option<String>),
}

/// Token de ativação (XDG activation) do clique em andamento. O painel do GNOME cria um por
/// clique e mostra o cursor de "ocupado" até o programa usá-lo (ou o tempo esgotar). Ele pode
/// chegar um pouco depois do clique: tenta por até ~20 ms.
fn activation_token() -> Option<String> {
    for _ in 0..10 {
        if let Some(t) = ksni::current_xdg_activation_token() {
            return Some(t);
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    None
}

struct AloTray {
    app_id: String,
    status: String,
    tx: async_channel::Sender<TrayEvent>,
}

impl ksni::Tray for AloTray {
    fn id(&self) -> String {
        self.app_id.clone()
    }
    fn title(&self) -> String {
        "Super AloLinux".into()
    }
    fn icon_name(&self) -> String {
        self.app_id.clone()
    }
    fn category(&self) -> ksni::Category {
        ksni::Category::Communications
    }
    // Clique simples no ícone abre a janela (o menu fica para o clique direito).
    fn activate(&mut self, _x: i32, _y: i32) {
        let _ = self.tx.try_send(TrayEvent::Show(activation_token()));
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::StandardItem;
        vec![
            StandardItem {
                label: self.status.clone(),
                enabled: false,
                ..Default::default()
            }
            .into(),
            ksni::MenuItem::Separator,
            StandardItem {
                label: "Abrir".into(),
                icon_name: "view-restore-symbolic".into(),
                activate: Box::new(|t: &mut Self| {
                    let _ = t.tx.try_send(TrayEvent::Show(activation_token()));
                }),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Sair".into(),
                icon_name: "application-exit-symbolic".into(),
                activate: Box::new(|t: &mut Self| {
                    let _ = t.tx.try_send(TrayEvent::Quit(activation_token()));
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}

/// Ícone de bandeja. Descartar encerra o ícone.
pub struct Background {
    tray: Arc<Mutex<Option<Handle<AloTray>>>>,
}

impl Background {
    pub fn start(app_id: &str, tx: async_channel::Sender<TrayEvent>) -> Background {
        let tray: Arc<Mutex<Option<Handle<AloTray>>>> = Arc::new(Mutex::new(None));
        {
            let (tray, app_id) = (tray.clone(), app_id.to_string());
            std::thread::spawn(move || {
                // Sem o "watcher" (GNOME puro, sem a extensão AppIndicator) o ícone só aparece
                // quando a extensão for ligada; o aplicativo funciona igual.
                let t = AloTray {
                    app_id,
                    status: "Iniciando…".into(),
                    tx,
                };
                match t.assume_sni_available(true).spawn() {
                    Ok(h) => *tray.lock().unwrap() = Some(h),
                    Err(e) => eprintln!("bandeja indisponível: {e}"),
                }
            });
        }
        Background { tray }
    }

    /// Texto do estado (registro, chamada) no menu do ícone da bandeja.
    pub fn set_status(&self, text: &str) {
        if let Some(h) = self.tray.lock().unwrap().as_ref() {
            h.update(|t| t.status = text.to_string());
        }
    }
}

impl Drop for Background {
    fn drop(&mut self) {
        if let Some(h) = self.tray.lock().unwrap().take() {
            // Não espera a confirmação: ao sair, o D-Bus já remove o ícone sozinho.
            drop(h.shutdown());
        }
    }
}

// ------------------------------------------------------------ início com a sessão

pub fn autostart_path(app_id: &str) -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("autostart").join(format!("{app_id}.desktop")))
}

/// Conteúdo do `.desktop` de autostart. `exe` é o caminho do binário.
pub fn autostart_entry(exe: &str) -> String {
    // Aspas duplas e barras invertidas têm significado no campo Exec.
    let quoted = format!(
        "\"{}\"",
        exe.replace('\\', "\\\\\\\\")
            .replace('"', "\\\\\"")
            .replace('$', "\\\\$")
            .replace('`', "\\\\`")
    );
    format!(
        "[Desktop Entry]\nType=Application\nName=Super AloLinux\n\
         Comment=Softphone SIP para FreePBX\nExec={quoted} --background\n\
         Icon=io.github.pedrohmartini.SuperAloLinux\nTerminal=false\n\
         X-GNOME-Autostart-enabled=true\n"
    )
}

/// Liga ou desliga o início com a sessão (cria ou apaga o arquivo em `~/.config/autostart`).
pub fn set_autostart(app_id: &str, enabled: bool) -> std::io::Result<()> {
    let Some(path) = autostart_path(app_id) else {
        return Ok(());
    };
    write_autostart(&path, enabled)
}

fn write_autostart(path: &Path, enabled: bool) -> std::io::Result<()> {
    if !enabled {
        return match std::fs::remove_file(path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    let exe = std::env::current_exe()?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, autostart_entry(&exe.to_string_lossy()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_has_exec_with_background_flag() {
        let e = autostart_entry("/usr/bin/super-alolinux");
        assert!(e.contains("Exec=\"/usr/bin/super-alolinux\" --background\n"));
        assert!(e.starts_with("[Desktop Entry]\n"));
    }

    #[test]
    fn entry_escapes_special_characters() {
        let e = autostart_entry("/opt/a b/\"x\"$y");
        assert!(e.contains(r#"Exec="/opt/a b/\\"x\\"\\$y" --background"#));
    }

    #[test]
    fn write_and_remove_autostart() {
        let dir = std::env::temp_dir().join(format!("alolinux-auto-{}", std::process::id()));
        let path = dir.join("autostart").join("x.desktop");
        write_autostart(&path, true).unwrap();
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .contains("--background"));
        write_autostart(&path, false).unwrap();
        assert!(!path.exists());
        write_autostart(&path, false).unwrap(); // já não existe: sem erro
        let _ = std::fs::remove_dir_all(dir);
    }
}
