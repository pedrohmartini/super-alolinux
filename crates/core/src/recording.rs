//! Arquivos das gravações de chamadas: nome e criação.

use std::io;
use std::path::{Path, PathBuf};

/// Nome (sem extensão) de uma gravação: data/hora local já formatada + número do outro lado.
/// O número vem da rede, então só passam caracteres seguros para um nome de arquivo.
pub fn file_stem(when: &str, number: &str) -> String {
    let number: String = number
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '_' | '.'))
        .take(40)
        .collect();
    if number.is_empty() {
        when.to_string()
    } else {
        format!("{when}_{number}")
    }
}

/// Cria `<dir>/<stem>.wav` vazio, só legível pelo usuário (0600; pasta nova 0700), sem
/// sobrescrever: se o nome já existe, tenta `<stem>_2`, `<stem>_3`...
pub fn create_file(dir: &Path, stem: &str) -> io::Result<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    for n in 1..1000 {
        let name = if n == 1 {
            format!("{stem}.wav")
        } else {
            format!("{stem}_{n}.wav")
        };
        let path = dir.join(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(_) => return Ok(path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::from(io::ErrorKind::AlreadyExists))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stem_drops_unsafe_characters() {
        assert_eq!(file_stem("2026-12-01", "1002"), "2026-12-01_1002");
        assert_eq!(file_stem("d", "../../etc/x y"), "d_....etcxy");
        assert_eq!(file_stem("d", ""), "d");
    }

    #[test]
    fn creates_private_files_without_overwriting() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("alolinux-rec-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = create_file(&dir, "x").unwrap();
        std::fs::write(&a, b"abc").unwrap();
        let b = create_file(&dir, "x").unwrap();
        assert_eq!(a, dir.join("x.wav"));
        assert_eq!(b, dir.join("x_2.wav"));
        assert_eq!(std::fs::read(&a).unwrap(), b"abc");
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&b), 0o600);
        assert_eq!(mode(&dir), 0o700);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
