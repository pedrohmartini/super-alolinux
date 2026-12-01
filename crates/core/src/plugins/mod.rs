//! Plugins: programas separados que recebem os eventos de chamada, uma linha JSON por evento,
//! pela entrada padrão. Só recebem: não controlam o telefone. O formato está em
//! `docs/PLUGINS.md`.

mod host;
mod protocol;

pub use host::{PluginHost, PluginInfo, PluginStatus, PluginUpdate, QUEUE_LEN};
pub use protocol::{CallData, CallFeed, PluginEvent, PROTOCOL_VERSION};

use crate::store;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

/// Arquivo que descreve o plugin, na raiz da pasta dele.
pub const MANIFEST: &str = "plugin.toml";
/// Limites de uma instalação (evita copiar a pasta pessoal por engano).
const MAX_FILES: usize = 2000;
const MAX_BYTES: u64 = 200 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Manifest {
    /// Nome mostrado na tela.
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    /// Versão do protocolo que o plugin entende.
    pub protocol: u32,
    /// Executável, relativo à pasta do plugin.
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
}

impl Manifest {
    /// Lê e valida o `plugin.toml` de `dir`.
    pub fn load(dir: &Path) -> Result<Manifest, String> {
        let text = std::fs::read_to_string(dir.join(MANIFEST))
            .map_err(|e| format!("não foi possível ler o {MANIFEST}: {e}"))?;
        let m: Manifest =
            toml::from_str(&text).map_err(|e| format!("{MANIFEST} inválido: {}", e.message()))?;
        if m.name.trim().is_empty() {
            return Err(format!("{MANIFEST}: o nome está vazio"));
        }
        if m.protocol != PROTOCOL_VERSION {
            return Err(format!(
                "o plugin usa o protocolo {}; este programa entende o {PROTOCOL_VERSION}",
                m.protocol
            ));
        }
        let command = Path::new(&m.command);
        let inside = command
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
        if !inside || !dir.join(command).is_file() {
            return Err(format!(
                "{MANIFEST}: \"command\" deve apontar para um arquivo dentro da pasta do plugin"
            ));
        }
        Ok(m)
    }
}

/// Identificador do plugin = nome da pasta.
pub fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && !id.starts_with('.')
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Onde ficam os plugins e o que pertence a eles, dentro da pasta de dados do programa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginDirs {
    root: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    enabled: BTreeSet<String>,
}

impl PluginDirs {
    pub fn new(data_dir: PathBuf) -> PluginDirs {
        PluginDirs { root: data_dir }
    }

    /// `~/.local/share/super-alolinux` (ou `ALOLINUX_DATA_DIR`).
    pub fn default_location() -> Option<PluginDirs> {
        store::data_dir().map(PluginDirs::new)
    }

    /// Pasta com um subdiretório por plugin instalado.
    pub fn installed(&self) -> PathBuf {
        self.root.join("plugins")
    }

    /// Arquivos que o plugin grava (sobrevivem à remoção do plugin).
    pub fn data(&self, id: &str) -> PathBuf {
        self.root.join("plugin-data").join(id)
    }

    /// Saída (stdout e stderr) da última execução.
    pub fn log(&self, id: &str) -> PathBuf {
        self.root.join("plugin-logs").join(format!("{id}.log"))
    }

    fn state_file(&self) -> PathBuf {
        self.root.join("plugins.toml")
    }

    pub fn enabled(&self) -> BTreeSet<String> {
        store::load::<State>(&self.state_file()).enabled
    }

    pub fn set_enabled(&self, id: &str, on: bool) -> Result<(), String> {
        let mut enabled = self.enabled();
        let changed = if on {
            enabled.insert(id.to_string())
        } else {
            enabled.remove(id)
        };
        if !changed {
            return Ok(());
        }
        store::save(&self.state_file(), &State { enabled })
    }

    /// Plugins presentes na pasta, em ordem de identificador; manifesto ruim vira `Err`.
    pub fn scan(&self) -> Vec<(String, Result<Manifest, String>)> {
        let Ok(entries) = std::fs::read_dir(self.installed()) else {
            return Vec::new();
        };
        let mut found: Vec<_> = entries
            .filter_map(Result::ok)
            .filter(|e| e.path().is_dir())
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|id| valid_id(id))
            .map(|id| {
                let manifest = Manifest::load(&self.installed().join(&id));
                (id, manifest)
            })
            .collect();
        found.sort_by(|a, b| a.0.cmp(&b.0));
        found
    }

    /// Copia a pasta `source` para a pasta de plugins. Entra **desligado**.
    pub fn install(&self, source: &Path) -> Result<String, String> {
        Manifest::load(source)?;
        let source = source
            .canonicalize()
            .map_err(|e| format!("{}: {e}", source.display()))?;
        let id = source
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|id| valid_id(id))
            .ok_or("o nome da pasta deve ter só letras sem acento, números, \"-\", \"_\" e \".\"")?
            .to_string();
        let installed = self.installed();
        std::fs::create_dir_all(&installed).map_err(|e| format!("{}: {e}", installed.display()))?;
        let target = installed.join(&id);
        if target.exists() {
            return Err(format!(
                "já existe um plugin \"{id}\": remova-o antes de adicionar de novo"
            ));
        }
        // Copia para uma pasta oculta e renomeia: nunca fica um plugin pela metade.
        let partial = installed.join(format!(".{id}.parcial"));
        let _ = std::fs::remove_dir_all(&partial);
        let result = self
            .set_enabled(&id, false)
            .and_then(|()| copy_tree(&source, &partial, &mut (0, 0)))
            .and_then(|()| std::fs::rename(&partial, &target).map_err(|e| e.to_string()));
        if result.is_err() {
            let _ = std::fs::remove_dir_all(&partial);
        }
        result.map(|()| id)
    }

    /// Apaga o plugin (os dados gravados por ele ficam).
    pub fn remove(&self, id: &str) -> Result<(), String> {
        if !valid_id(id) {
            return Err(format!("identificador inválido: {id}"));
        }
        self.set_enabled(id, false)?;
        let dir = self.installed().join(id);
        std::fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))
    }
}

fn copy_tree(from: &Path, to: &Path, total: &mut (usize, u64)) -> Result<(), String> {
    let fail = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    std::fs::create_dir(to).map_err(|e| fail(to, e))?;
    for entry in std::fs::read_dir(from).map_err(|e| fail(from, e))? {
        let entry = entry.map_err(|e| fail(from, e))?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|e| fail(&path, e))?;
        let target = to.join(entry.file_name());
        total.0 += 1;
        if total.0 > MAX_FILES {
            return Err(format!("a pasta tem mais de {MAX_FILES} arquivos"));
        }
        if kind.is_dir() {
            copy_tree(&path, &target, total)?;
        } else if kind.is_file() {
            total.1 += entry.metadata().map_err(|e| fail(&path, e))?.len();
            if total.1 > MAX_BYTES {
                return Err("a pasta é grande demais para um plugin".into());
            }
            // `copy` mantém a permissão de execução.
            std::fs::copy(&path, &target).map_err(|e| fail(&path, e))?;
        } else {
            return Err(format!(
                "{}: links e arquivos especiais não são aceitos",
                path.display()
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Pasta temporária apagada ao fim do teste.
    pub struct Tmp(pub PathBuf);

    impl Tmp {
        pub fn new(name: &str) -> Tmp {
            let d = std::env::temp_dir()
                .join(format!("alolinux-plugins-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Tmp(d)
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Cria uma pasta de plugin com um script `sh`.
    pub fn plugin(parent: &Path, id: &str, script: &str) -> PathBuf {
        let dir = parent.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(MANIFEST),
            "name = \"Teste\"\nversion = \"1.0\"\nprotocol = 1\ncommand = \"run.sh\"\n",
        )
        .unwrap();
        let run = dir.join("run.sh");
        std::fs::write(&run, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o755)).unwrap();
        dir
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{plugin, Tmp};
    use super::*;

    #[test]
    fn install_enable_and_remove() {
        let tmp = Tmp::new("install");
        let dirs = PluginDirs::new(tmp.0.join("dados"));
        let source = plugin(&tmp.0.join("origem"), "exemplo", "cat");
        // Estado antigo com o mesmo nome não liga o plugin novo.
        dirs.set_enabled("exemplo", true).unwrap();

        assert_eq!(dirs.install(&source).unwrap(), "exemplo");
        assert!(dirs.enabled().is_empty());
        let found = dirs.scan();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1.as_ref().unwrap().name, "Teste");
        assert!(dirs.install(&source).unwrap_err().contains("já existe"));

        dirs.set_enabled("exemplo", true).unwrap();
        assert!(dirs.enabled().contains("exemplo"));
        std::fs::create_dir_all(dirs.data("exemplo")).unwrap();
        dirs.remove("exemplo").unwrap();
        assert!(dirs.scan().is_empty());
        assert!(dirs.enabled().is_empty());
        assert!(dirs.data("exemplo").exists());
        assert!(source.exists(), "a pasta de origem não é tocada");
    }

    #[test]
    fn rejects_bad_manifests() {
        let tmp = Tmp::new("manifest");
        let dir = plugin(&tmp.0, "p", "cat");
        let write = |text: &str| std::fs::write(dir.join(MANIFEST), text).unwrap();
        let base = "name = \"x\"\nversion = \"1\"\n";
        for (rest, expected) in [
            ("protocol = 99\ncommand = \"run.sh\"", "protocolo 99"),
            ("protocol = 1\ncommand = \"/bin/sh\"", "dentro da pasta"),
            ("protocol = 1\ncommand = \"../p/run.sh\"", "dentro da pasta"),
            ("protocol = 1\ncommand = \"nada\"", "dentro da pasta"),
            ("protocol = 1", "inválido"),
        ] {
            write(&format!("{base}{rest}\n"));
            let e = Manifest::load(&dir).unwrap_err();
            assert!(e.contains(expected), "{rest}: {e}");
        }
        assert!(Manifest::load(&tmp.0).is_err(), "pasta sem manifesto");
    }

    #[test]
    fn refuses_links_and_leaves_nothing_behind() {
        let tmp = Tmp::new("links");
        let dirs = PluginDirs::new(tmp.0.join("dados"));
        let source = plugin(&tmp.0, "com-link", "cat");
        std::os::unix::fs::symlink("/etc/hostname", source.join("atalho")).unwrap();
        assert!(dirs.install(&source).unwrap_err().contains("links"));
        assert_eq!(std::fs::read_dir(dirs.installed()).unwrap().count(), 0);
    }

    #[test]
    fn ids_cannot_escape_the_folder() {
        assert!(valid_id("registro-ligacoes_2.0"));
        for bad in ["", ".", "..", ".oculto", "a/b", "com espaço", "ação"] {
            assert!(!valid_id(bad), "{bad:?}");
        }
        let tmp = Tmp::new("ids");
        assert!(PluginDirs::new(tmp.0.clone()).remove("..").is_err());
    }
}
