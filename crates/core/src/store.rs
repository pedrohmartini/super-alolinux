//! Histórico de chamadas e favoritos: arquivos TOML pequenos, gravados de forma atômica.
//! Dados do usuário (não são segredos), mas ficam com permissão 0600 por privacidade.

use crate::call_model::{Direction, Notice};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Quantas chamadas o histórico guarda.
pub const MAX_HISTORY: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// Conversamos (recebida ou feita).
    Answered,
    /// Recebida e ninguém atendeu.
    Missed,
    /// Recebida e recusada por nós.
    Rejected,
    /// Feita e não completou (ocupado, não atendeu, erro).
    Unanswered,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    /// Segundos desde 1970 (UTC).
    pub when: u64,
    /// Nome para exibir.
    pub peer: String,
    /// Número/ramal para ligar de volta.
    pub number: String,
    pub direction: Direction,
    pub outcome: Outcome,
    pub duration_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Favorite {
    pub name: String,
    pub number: String,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct History {
    #[serde(default)]
    pub entries: Vec<HistoryEntry>,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Favorites {
    #[serde(default)]
    pub entries: Vec<Favorite>,
}

impl HistoryEntry {
    /// Registro de uma chamada encerrada (`None` para outros avisos).
    /// `declined_by_user`: recusamos esta chamada recebida.
    pub fn from_notice(n: &Notice, declined_by_user: bool, when: u64) -> Option<Self> {
        let Notice::CallEnded {
            peer,
            number,
            direction,
            duration,
            ..
        } = n
        else {
            return None;
        };
        let outcome = match (duration, direction) {
            (Some(_), _) => Outcome::Answered,
            (None, Direction::Incoming) if declined_by_user => Outcome::Rejected,
            (None, Direction::Incoming) => Outcome::Missed,
            (None, Direction::Outgoing) => Outcome::Unanswered,
        };
        Some(HistoryEntry {
            when,
            peer: peer.clone(),
            number: number.clone(),
            direction: *direction,
            outcome,
            duration_secs: duration.map_or(0, |d| d.as_secs()),
        })
    }
}

impl HistoryEntry {
    /// Rótulo curto para a lista (ex.: `↙ Perdida`).
    pub fn label(&self) -> &'static str {
        match (self.outcome, self.direction) {
            (Outcome::Answered, Direction::Incoming) => "↙ Recebida",
            (Outcome::Answered, Direction::Outgoing) => "↗ Feita",
            (Outcome::Missed, _) => "✕ Perdida",
            (Outcome::Rejected, _) => "✕ Recusada",
            (Outcome::Unanswered, _) => "↗ Sem resposta",
        }
    }
}

impl History {
    /// Mais recente primeiro; descarta o excedente.
    pub fn push(&mut self, e: HistoryEntry) {
        self.entries.insert(0, e);
        self.entries.truncate(MAX_HISTORY);
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

impl Favorites {
    /// Adiciona ou atualiza o nome de um número já existente.
    pub fn add(&mut self, name: &str, number: &str) {
        let (name, number) = (name.trim(), number.trim());
        if number.is_empty() {
            return;
        }
        let name = if name.is_empty() { number } else { name };
        match self.entries.iter_mut().find(|f| f.number == number) {
            Some(f) => f.name = name.to_string(),
            None => self.entries.push(Favorite {
                name: name.to_string(),
                number: number.to_string(),
            }),
        }
    }

    pub fn remove(&mut self, number: &str) {
        self.entries.retain(|f| f.number != number);
    }

    pub fn contains(&self, number: &str) -> bool {
        self.entries.iter().any(|f| f.number == number)
    }
}

/// Lê um arquivo TOML; arquivo ausente ou corrompido vira o valor padrão (vazio).
pub fn load<T: Default + for<'de> Deserialize<'de>>(path: &Path) -> T {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default()
}

/// Grava de forma atômica (arquivo temporário + rename), com permissão 0600.
pub fn save<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    use std::io::Write;
    let text = toml::to_string_pretty(value).map_err(|e| e.to_string())?;
    let dir = path.parent().ok_or("caminho sem pasta")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let tmp = path.with_extension("toml.tmp");
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    let mut f = opts
        .open(&tmp)
        .map_err(|e| format!("{}: {e}", tmp.display()))?;
    f.write_all(text.as_bytes())
        .and_then(|_| f.sync_all())
        .map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

/// Pasta de dados: `$ALOLINUX_DATA_DIR` (testes), `$XDG_DATA_HOME/super-alolinux` ou
/// `~/.local/share/super-alolinux`.
pub fn data_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("ALOLINUX_DATA_DIR") {
        return Some(PathBuf::from(d));
    }
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Some(base.join("super-alolinux"))
}

pub fn history_path() -> Option<PathBuf> {
    data_dir().map(|d| d.join("history.toml"))
}

/// Favoritos ficam ao lado do `config.toml`.
pub fn favorites_path(config_path: &Path) -> Option<PathBuf> {
    config_path.parent().map(|d| d.join("favorites.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(n: u64) -> HistoryEntry {
        HistoryEntry {
            when: n,
            peer: format!("Pessoa {n}"),
            number: n.to_string(),
            direction: Direction::Incoming,
            outcome: Outcome::Missed,
            duration_secs: 0,
        }
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("alolinux-store-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn entries_from_ended_calls() {
        use std::time::Duration;
        let ended = |direction, duration| Notice::CallEnded {
            call_id: 1,
            peer: "Ana".into(),
            number: "1005".into(),
            direction,
            duration,
            reason: String::new(),
        };
        let f = |n: &Notice, declined| HistoryEntry::from_notice(n, declined, 9).unwrap();
        let s65 = Some(Duration::from_secs(65));
        let e = f(&ended(Direction::Outgoing, s65), false);
        assert_eq!(
            (e.outcome, e.duration_secs, e.number.as_str()),
            (Outcome::Answered, 65, "1005")
        );
        assert_eq!(
            f(&ended(Direction::Incoming, None), false).outcome,
            Outcome::Missed
        );
        assert_eq!(
            f(&ended(Direction::Incoming, None), true).outcome,
            Outcome::Rejected
        );
        assert_eq!(
            f(&ended(Direction::Outgoing, None), false).outcome,
            Outcome::Unanswered
        );
        assert_eq!(
            HistoryEntry::from_notice(&Notice::Error("x".into()), false, 9),
            None
        );
    }

    #[test]
    fn history_is_newest_first_and_capped() {
        let mut h = History::default();
        for i in 0..(MAX_HISTORY as u64 + 5) {
            h.push(entry(i));
        }
        assert_eq!(h.entries.len(), MAX_HISTORY);
        assert_eq!(h.entries[0].when, MAX_HISTORY as u64 + 4);
        h.clear();
        assert!(h.entries.is_empty());
    }

    #[test]
    fn favorites_add_update_remove() {
        let mut f = Favorites::default();
        f.add("  Maria ", " 1002 ");
        f.add("", "1003");
        f.add("Maria Souza", "1002"); // mesmo número: só renomeia
        f.add("x", "  "); // sem número: ignora
        assert_eq!(f.entries.len(), 2);
        assert_eq!(f.entries[0].name, "Maria Souza");
        assert_eq!(f.entries[1].name, "1003");
        assert!(f.contains("1002"));
        f.remove("1002");
        assert!(!f.contains("1002"));
    }

    #[test]
    fn save_and_load_round_trip_privately() {
        let dir = tmp("rt");
        let path = dir.join("sub/history.toml");
        let mut h = History::default();
        h.push(HistoryEntry {
            duration_secs: 65,
            outcome: Outcome::Answered,
            direction: Direction::Outgoing,
            ..entry(7)
        });
        save(&path, &h).unwrap();
        let back: History = load(&path);
        assert_eq!(back, h);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert!(!path.with_extension("toml.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_or_corrupt_files_become_empty() {
        let dir = tmp("bad");
        std::fs::create_dir_all(&dir).unwrap();
        let none: Favorites = load(&dir.join("nao-existe.toml"));
        assert!(none.entries.is_empty());
        let bad = dir.join("favorites.toml");
        std::fs::write(&bad, "isto não é [toml").unwrap();
        let f: Favorites = load(&bad);
        assert!(f.entries.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
