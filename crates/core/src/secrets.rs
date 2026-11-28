//! Senha do ramal no chaveiro do sistema (Secret Service, ex.: GNOME Keyring), em Rust puro.
//!
//! Ordem de busca da senha: `config.toml` → variável `ALOLINUX_PASSWORD` → chaveiro.

use crate::config::{Config, ConfigError, PASSWORD_ENV};

pub const SERVICE: &str = "super-alolinux";

/// Onde as senhas são guardadas (abstração para testar sem chaveiro real).
pub trait SecretStore {
    fn get(&self, key: &str) -> Result<Option<String>, String>;
    fn set(&self, key: &str, secret: &str) -> Result<(), String>;
    fn delete(&self, key: &str) -> Result<(), String>;
}

/// Variável de ambiente que desliga o chaveiro (`ALOLINUX_KEYRING=off`): a senha vai para o
/// `config.toml`. Útil sem Secret Service e em testes automáticos.
pub const KEYRING_ENV: &str = "ALOLINUX_KEYRING";

/// Chaveiro do sistema via Secret Service (D-Bus).
///
/// ATENÇÃO: as chamadas podem BLOQUEAR por dezenas de segundos (chaveiro travado, bloqueado
/// esperando senha, serviço sem resposta). Nunca as faça na thread da interface.
pub struct SystemKeyring {
    service: String,
    enabled: bool,
}

impl SystemKeyring {
    pub fn new() -> Self {
        SystemKeyring {
            service: SERVICE.to_string(),
            enabled: !std::env::var(KEYRING_ENV).is_ok_and(|v| v.eq_ignore_ascii_case("off")),
        }
    }

    /// Usa outro nome de serviço (testes não devem tocar nos itens reais).
    pub fn with_service(service: impl Into<String>) -> Self {
        SystemKeyring {
            service: service.into(),
            enabled: true,
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    fn entry(&self, key: &str) -> Result<keyring::Entry, String> {
        keyring::Entry::new(&self.service, key).map_err(|e| e.to_string())
    }
}

impl Default for SystemKeyring {
    fn default() -> Self {
        Self::new()
    }
}

const DISABLED: &str = "chaveiro desativado (ALOLINUX_KEYRING=off)";

impl SecretStore for SystemKeyring {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        if !self.enabled {
            return Ok(None);
        }
        match self.entry(key)?.get_password() {
            Ok(p) => Ok(Some(p)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn set(&self, key: &str, secret: &str) -> Result<(), String> {
        if !self.enabled {
            return Err(DISABLED.into());
        }
        self.entry(key)?
            .set_password(secret)
            .map_err(|e| e.to_string())
    }

    fn delete(&self, key: &str) -> Result<(), String> {
        if !self.enabled {
            return Ok(());
        }
        match self.entry(key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// Chave do item no chaveiro: `ramal@servidor`.
pub fn secret_key(config: &Config) -> String {
    format!("{}@{}", config.account.username, config.account.server)
}

/// Fecha o salvamento das configurações: decide onde a senha fica e grava o `config.toml`.
///
/// - `new_password`: senha digitada (`None` = não mexeu);
/// - `keyring`: resultado de guardá-la no chaveiro (`None` se ainda não foi tentado/expirou);
/// - `previous_file_password`: senha que já estava no arquivo (mantida se nada foi digitado).
///
/// Retorna a configuração gravada e a mensagem para o usuário.
pub fn apply_saved_settings(
    mut cfg: Config,
    new_password: Option<String>,
    keyring: Option<Result<(), String>>,
    previous_file_password: Option<String>,
    path: &std::path::Path,
) -> Result<(Config, String), String> {
    let note = match new_password {
        Some(pw) => match keyring {
            Some(Ok(())) => {
                cfg.account.password = None;
                "Configurações salvas. Senha guardada no chaveiro do sistema.".to_string()
            }
            other => {
                let why = match other {
                    Some(Err(e)) => e,
                    _ => "sem resposta do chaveiro".to_string(),
                };
                cfg.account.password = Some(pw);
                format!(
                    "Configurações salvas. Chaveiro indisponível ({why}): a senha ficou no \
                     config.toml (permissão 600)."
                )
            }
        },
        None => {
            cfg.account.password = previous_file_password;
            "Configurações salvas.".to_string()
        }
    };
    cfg.save(path).map_err(|e| e.to_string())?;
    Ok((cfg, note))
}

/// Resolve a senha: arquivo → ambiente → chaveiro. `env` é o valor de `ALOLINUX_PASSWORD`.
pub fn resolve_password(
    config: &Config,
    env: Option<String>,
    store: &dyn SecretStore,
) -> Result<String, ConfigError> {
    let non_empty = |s: &String| !s.is_empty();
    if let Some(p) = config.account.password.clone().filter(non_empty) {
        return Ok(p);
    }
    if let Some(p) = env.filter(non_empty) {
        return Ok(p);
    }
    // Falha do chaveiro (indisponível, bloqueado) não é fatal por si: cai na mensagem de "sem senha".
    if let Ok(Some(p)) = store.get(&secret_key(config)) {
        if !p.is_empty() {
            return Ok(p);
        }
    }
    Err(ConfigError::Invalid(format!(
        "senha não informada (guarde-a nas Configurações, ou use a variável {PASSWORD_ENV})"
    )))
}

/// Resolve usando o ambiente real e o chaveiro do sistema.
pub fn resolve_password_system(config: &Config) -> Result<String, ConfigError> {
    resolve_password(
        config,
        std::env::var(PASSWORD_ENV).ok(),
        &SystemKeyring::new(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    #[derive(Default)]
    struct Fake {
        items: RefCell<HashMap<String, String>>,
        broken: bool,
    }

    impl SecretStore for Fake {
        fn get(&self, key: &str) -> Result<Option<String>, String> {
            if self.broken {
                return Err("sem Secret Service".into());
            }
            Ok(self.items.borrow().get(key).cloned())
        }
        fn set(&self, key: &str, secret: &str) -> Result<(), String> {
            if self.broken {
                return Err("sem Secret Service".into());
            }
            self.items.borrow_mut().insert(key.into(), secret.into());
            Ok(())
        }
        fn delete(&self, key: &str) -> Result<(), String> {
            self.items.borrow_mut().remove(key);
            Ok(())
        }
    }

    fn cfg(password: Option<&str>) -> Config {
        let mut c = Config::new("pbx.local", "1001");
        c.account.password = password.map(Into::into);
        c
    }

    fn temp_path(name: &str) -> std::path::PathBuf {
        let d =
            std::env::temp_dir().join(format!("alolinux-secrets-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join("config.toml")
    }

    #[test]
    fn saved_password_goes_to_keyring_and_stays_out_of_the_file() {
        let path = temp_path("ok");
        let (cfg, note) = apply_saved_settings(
            cfg(Some("velha")),
            Some("nova".into()),
            Some(Ok(())),
            None,
            &path,
        )
        .unwrap();
        assert_eq!(cfg.account.password, None);
        assert!(
            note.contains("chaveiro do sistema") && !note.contains("indisponível"),
            "{note}"
        );
        let file = std::fs::read_to_string(&path).unwrap();
        assert!(
            !file.contains("password") && !file.contains("nova"),
            "{file}"
        );
    }

    #[test]
    fn saved_password_falls_back_to_the_file_when_keyring_fails_or_times_out() {
        for (kr, why) in [
            (
                Some(Err("sem Secret Service".to_string())),
                "sem Secret Service",
            ),
            (None, "sem resposta"),
        ] {
            let path = temp_path("fallback");
            let (c, note) =
                apply_saved_settings(cfg(None), Some("nova".into()), kr, None, &path).unwrap();
            assert_eq!(c.account.password.as_deref(), Some("nova"));
            assert!(note.contains(why) && note.contains("config.toml"), "{note}");
            assert!(std::fs::read_to_string(&path).unwrap().contains("nova"));
        }
    }

    #[test]
    fn no_new_password_keeps_the_previous_one_in_the_file() {
        let path = temp_path("keep");
        let (c, note) =
            apply_saved_settings(cfg(None), None, None, Some("antiga".into()), &path).unwrap();
        assert_eq!(c.account.password.as_deref(), Some("antiga"));
        assert_eq!(note, "Configurações salvas.");
        // e sem senha anterior, continua sem
        let (c, _) = apply_saved_settings(cfg(None), None, None, None, &path).unwrap();
        assert_eq!(c.account.password, None);
    }

    #[test]
    fn invalid_settings_are_not_written() {
        let path = temp_path("invalid");
        let mut bad = cfg(None);
        bad.account.server = "servidor com espaço".into();
        assert!(apply_saved_settings(bad, Some("x".into()), Some(Ok(())), None, &path).is_err());
        assert!(!path.exists());
    }

    #[test]
    fn disabled_keyring_never_touches_dbus() {
        let k = SystemKeyring {
            service: "nunca-usado".into(),
            enabled: false,
        };
        assert!(!k.is_enabled());
        assert_eq!(k.get("a@b"), Ok(None));
        assert!(k.set("a@b", "x").unwrap_err().contains("desativado"));
        assert_eq!(k.delete("a@b"), Ok(()));
    }

    #[test]
    fn key_format() {
        assert_eq!(secret_key(&cfg(None)), "1001@pbx.local");
    }

    #[test]
    fn precedence_file_then_env_then_keyring() {
        let store = Fake::default();
        store.set("1001@pbx.local", "do-chaveiro").unwrap();
        let env = || Some("do-ambiente".to_string());

        assert_eq!(
            resolve_password(&cfg(Some("do-arquivo")), env(), &store).unwrap(),
            "do-arquivo"
        );
        assert_eq!(
            resolve_password(&cfg(None), env(), &store).unwrap(),
            "do-ambiente"
        );
        assert_eq!(
            resolve_password(&cfg(None), None, &store).unwrap(),
            "do-chaveiro"
        );
        // valores vazios são ignorados
        assert_eq!(
            resolve_password(&cfg(Some("")), Some(String::new()), &store).unwrap(),
            "do-chaveiro"
        );
    }

    #[test]
    fn missing_password_error_names_both_ways_to_fix() {
        let err = resolve_password(&cfg(None), None, &Fake::default())
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("Configurações") && err.contains("ALOLINUX_PASSWORD"),
            "{err}"
        );
    }

    #[test]
    fn unavailable_keyring_is_not_a_crash() {
        let broken = Fake {
            broken: true,
            ..Default::default()
        };
        assert!(resolve_password(&cfg(None), None, &broken).is_err());
        // mas arquivo/ambiente continuam valendo
        assert_eq!(
            resolve_password(&cfg(Some("x")), None, &broken).unwrap(),
            "x"
        );
        assert_eq!(
            resolve_password(&cfg(None), Some("y".into()), &broken).unwrap(),
            "y"
        );
    }
}
