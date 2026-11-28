//! Configuração em TOML. A senha pode vir do arquivo ou da variável `ALOLINUX_PASSWORD`.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};

pub const PASSWORD_ENV: &str = "ALOLINUX_PASSWORD";

#[derive(Debug)]
pub enum ConfigError {
    Io(PathBuf, std::io::Error),
    Parse(String),
    Invalid(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Io(p, e) => write!(f, "não foi possível ler {}: {e}", p.display()),
            ConfigError::Parse(e) => write!(f, "configuração inválida: {e}"),
            ConfigError::Invalid(e) => write!(f, "configuração inválida: {e}"),
        }
    }
}

impl std::error::Error for ConfigError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Transport {
    #[default]
    Udp,
    Tcp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AccountSection {
    /// `host` ou `host:porta` do FreePBX.
    pub server: String,
    /// Número do ramal.
    pub username: String,
    /// Prefira a variável de ambiente `ALOLINUX_PASSWORD` a gravar a senha aqui.
    pub password: Option<String>,
    pub display_name: Option<String>,
    #[serde(default)]
    pub transport: Transport,
}

/// Cancelamento de eco (medido em `crates/pjsua/tests/echo_processing.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EchoCanceller {
    /// Sem cancelamento de eco (nem pré-processamento de ruído).
    Off,
    /// Speex (padrão do PJSIP): eco + denoise sempre ligado.
    Speex,
    /// WebRTC antigo: eco + supressão de ruído opcional.
    Webrtc,
    /// WebRTC AEC3 (padrão): eco + supressão de ruído opcional (~12 dB) + ganho automático
    /// opcional. Preferido em teste de ouvido, por medição e por um usuário.
    #[default]
    Webrtc3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum EchoAggressiveness {
    #[default]
    Default,
    Conservative,
    Moderate,
    Aggressive,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AudioSection {
    /// Id ou parte do nome do dispositivo (veja `alolinux devices`). Vazio = padrão.
    pub capture_device: Option<String>,
    pub playback_device: Option<String>,
    /// Cancelador de eco em ms (0 desliga). Vazio = padrão do PJSIP.
    pub echo_tail_ms: Option<u32>,
    #[serde(default)]
    pub echo_canceller: EchoCanceller,
    /// Supressão de ruído (só com `webrtc`/`webrtc3`; o `speex` sempre suprime).
    #[serde(default = "default_true")]
    pub noise_suppression: bool,
    /// Agressividade da supressão do ECO (só `webrtc`); não controla ruído.
    #[serde(default)]
    pub echo_aggressiveness: EchoAggressiveness,
    /// Ganho automático do microfone (só com `webrtc3`).
    #[serde(default)]
    pub auto_gain: bool,
}

fn default_true() -> bool {
    true
}

impl Default for AudioSection {
    fn default() -> Self {
        AudioSection {
            capture_device: None,
            playback_device: None,
            echo_tail_ms: None,
            echo_canceller: EchoCanceller::default(),
            noise_suppression: true,
            echo_aggressiveness: EchoAggressiveness::default(),
            auto_gain: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NetworkSection {
    /// Porta SIP local (0 = automática).
    #[serde(default)]
    pub local_port: u16,
    #[serde(default = "default_keepalive")]
    pub keepalive_secs: u32,
}

fn default_keepalive() -> u32 {
    15
}

impl Default for NetworkSection {
    fn default() -> Self {
        NetworkSection {
            local_port: 0,
            keepalive_secs: default_keepalive(),
        }
    }
}

fn default_codecs() -> Vec<String> {
    ["opus", "G722", "PCMA", "PCMU"]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Ordem de preferência dos codecs; os não listados ficam desabilitados.
    /// (Primeiro campo: em TOML os valores simples vêm antes das tabelas.)
    #[serde(default = "default_codecs")]
    pub codecs: Vec<String>,
    pub account: AccountSection,
    #[serde(default)]
    pub audio: AudioSection,
    #[serde(default)]
    pub network: NetworkSection,
}

pub const EXAMPLE: &str = r#"# Super AloLinux — configuração de exemplo.
# Não versione este arquivo se ele contiver a senha.
# Alternativa mais segura: deixe `password` de fora e exporte ALOLINUX_PASSWORD.

# Ordem de preferência dos codecs (os não listados ficam desabilitados).
codecs = ["opus", "G722", "PCMA", "PCMU"]

[account]
server = "pbx.exemplo.com.br"   # ou "192.168.0.10:5060"
username = "1001"
# password = "senha-do-ramal"
display_name = "Seu Nome"
transport = "udp"               # "udp" ou "tcp"

[audio]
# Veja os dispositivos com: alolinux devices
# Em desktops com PipeWire/PulseAudio use "pipewire" (ou "default"). Dispositivos
# "hw:"/"plughw:" falam direto com a placa e normalmente estão ocupados pelo servidor de som.
# capture_device = "pipewire"
# playback_device = "pipewire"
# echo_tail_ms = 200

# Processamento da voz. Valores medidos com sinal SINTÉTICO (crates/pjsua/tests/echo_processing.rs),
# que não substitui testar de ouvido na sua sala e com o seu fone:
#   echo_canceller = "off" | "speex" | "webrtc" | "webrtc3"   (padrão: webrtc3)
#   - speex:   eco + denoise do Speex, sempre ligado (ruído constante: -8 a -11 dB)
#   - webrtc3: eco + supressão ligada por noise_suppression (ruído constante: -10 a -12 dB)
#              + ganho automático opcional (auto_gain, ainda não medido)
#   - webrtc:  eco + supressão ligada por noise_suppression (ruído constante: ~ -6 dB)
#   Compare ouvindo: alolinux run --echo-canceller webrtc3   (e depois speex)
# echo_canceller = "webrtc3"
# noise_suppression = true          # só webrtc e webrtc3
# echo_aggressiveness = "default"   # "default"|"conservative"|"moderate"|"aggressive" (só webrtc; afeta o ECO, não o ruído)
# auto_gain = false                 # só webrtc3

[network]
local_port = 0
keepalive_secs = 15
"#;

/// Caminho padrão: `$XDG_CONFIG_HOME/super-alolinux/config.toml` (ou `~/.config/...`).
pub fn default_path() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("super-alolinux").join("config.toml"))
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, ConfigError> {
        let text =
            std::fs::read_to_string(path).map_err(|e| ConfigError::Io(path.to_path_buf(), e))?;
        Config::parse(&text)
    }

    pub fn parse(text: &str) -> Result<Config, ConfigError> {
        let cfg: Config = toml::from_str(text).map_err(|e| ConfigError::Parse(e.to_string()))?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Confere os campos (servidor, ramal, codecs).
    pub fn validate(&self) -> Result<(), ConfigError> {
        let bad = |m: &str| Err(ConfigError::Invalid(m.to_string()));
        let a = &self.account;
        if a.server.is_empty()
            || a.server
                .chars()
                .any(|c| c.is_whitespace() || matches!(c, '<' | '>' | '"' | '@' | ';' | '/'))
        {
            return bad("account.server deve ser `host` ou `host:porta`");
        }
        if a.username.is_empty()
            || a.username
                .chars()
                .any(|c| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '+')))
        {
            return bad("account.username deve conter só letras, números e . _ - +");
        }
        if self.codecs.iter().any(|c| c.trim().is_empty()) {
            return bad("codecs contém nome vazio");
        }
        Ok(())
    }

    /// Configuração mínima (servidor + ramal), com os demais campos no padrão.
    pub fn new(server: impl Into<String>, username: impl Into<String>) -> Config {
        Config {
            codecs: default_codecs(),
            account: AccountSection {
                server: server.into(),
                username: username.into(),
                password: None,
                display_name: None,
                transport: Transport::default(),
            },
            audio: AudioSection::default(),
            network: NetworkSection::default(),
        }
    }

    pub fn to_toml(&self) -> Result<String, ConfigError> {
        toml::to_string_pretty(self).map_err(|e| ConfigError::Parse(e.to_string()))
    }

    /// Grava o arquivo de forma atômica e com permissão 600 (pode conter a senha).
    /// Comentários do arquivo anterior não são preservados.
    pub fn save(&self, path: &Path) -> Result<(), ConfigError> {
        self.validate()?;
        let text = self.to_toml()?;
        let io = |e| ConfigError::Io(path.to_path_buf(), e);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
        let tmp = path.with_extension("toml.tmp");
        {
            use std::io::Write;
            let mut opts = std::fs::OpenOptions::new();
            opts.write(true).create(true).truncate(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
            let mut f = opts.open(&tmp).map_err(io)?;
            f.write_all(text.as_bytes()).map_err(io)?;
            f.sync_all().map_err(io)?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600)).map_err(io)?;
        }
        std::fs::rename(&tmp, path).map_err(io)
    }

    /// Senha do arquivo ou, se ausente, da variável `ALOLINUX_PASSWORD`.
    pub fn password(&self) -> Result<String, ConfigError> {
        self.account
            .password
            .clone()
            .filter(|p| !p.is_empty())
            .or_else(|| std::env::var(PASSWORD_ENV).ok().filter(|p| !p.is_empty()))
            .ok_or_else(|| {
                ConfigError::Invalid(format!(
                    "senha não informada (use account.password ou a variável {PASSWORD_ENV})"
                ))
            })
    }

    /// Converte um destino digitado (ramal ou URI) em URI SIP.
    pub fn dial_uri(&self, target: &str) -> Result<String, ConfigError> {
        let t = target.trim();
        if t.is_empty() {
            return Err(ConfigError::Invalid("destino vazio".into()));
        }
        if t.starts_with("sip:") || t.starts_with("sips:") {
            return Ok(t.to_string());
        }
        if !t
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '*' | '#' | '.' | '_' | '-'))
        {
            return Err(ConfigError::Invalid(format!("destino inválido: {t:?}")));
        }
        // `#` precisa ir escapado dentro de URIs SIP.
        let user = t.replace('#', "%23");
        Ok(format!("sip:{user}@{}", self.account.server))
    }
}

/// Aviso se o arquivo contém senha e é legível por outros usuários.
#[cfg(unix)]
pub fn permission_warning(path: &Path, cfg: &Config) -> Option<String> {
    use std::os::unix::fs::PermissionsExt;
    if cfg.account.password.as_deref().is_none_or(str::is_empty) {
        return None;
    }
    let mode = std::fs::metadata(path).ok()?.permissions().mode();
    (mode & 0o077 != 0).then(|| {
        format!(
            "{} contém a senha e é legível por outros usuários (modo {:o}); rode: chmod 600 {}",
            path.display(),
            mode & 0o777,
            path.display()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: &str = "[account]\nserver=\"pbx.local\"\nusername=\"1001\"\n";

    #[test]
    fn minimal_config_gets_defaults() {
        let c = Config::parse(MIN).unwrap();
        assert_eq!(c.account.transport, Transport::Udp);
        assert_eq!(c.network.keepalive_secs, 15);
        assert_eq!(c.codecs[0], "opus");
        assert!(c.audio.capture_device.is_none());
    }

    #[test]
    fn audio_defaults_and_overrides() {
        let c = Config::parse(MIN).unwrap();
        assert_eq!(c.audio.echo_canceller, EchoCanceller::Webrtc3);
        assert!(c.audio.noise_suppression);
        assert!(!c.audio.auto_gain);

        let c = Config::parse(&format!(
            "{MIN}\n[audio]\necho_canceller = \"webrtc\"\necho_aggressiveness = \"aggressive\"\nnoise_suppression = false\nauto_gain = true\n"
        ))
        .unwrap();
        assert_eq!(c.audio.echo_canceller, EchoCanceller::Webrtc);
        assert_eq!(c.audio.echo_aggressiveness, EchoAggressiveness::Aggressive);
        assert!(!c.audio.noise_suppression);
        assert!(c.audio.auto_gain);

        assert!(Config::parse(&format!("{MIN}\n[audio]\necho_canceller = \"xyz\"\n")).is_err());
    }

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("alolinux-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn save_and_reload_round_trip() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("sub").join("config.toml");
        let mut c = Config::new("pbx.local:5070", "1001");
        c.account.password = Some("segredo".into());
        c.account.display_name = Some("Maria".into());
        c.account.transport = Transport::Tcp;
        c.audio.capture_device = Some("pipewire".into());
        c.audio.echo_canceller = EchoCanceller::Speex;
        c.audio.noise_suppression = false;
        c.audio.auto_gain = true;
        c.audio.echo_aggressiveness = EchoAggressiveness::Moderate;
        c.audio.echo_tail_ms = Some(150);
        c.network.local_port = 5099;
        c.codecs = vec!["PCMU".into(), "opus".into()];
        c.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), c);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    #[cfg(unix)]
    fn saved_file_is_private_and_replaces_atomically() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp_dir("perms");
        let path = dir.join("config.toml");
        std::fs::create_dir_all(&dir).unwrap();
        // um arquivo antigo, legível por todos, é substituído por um 600
        std::fs::write(&path, "x").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        Config::new("pbx.local", "1001").save(&path).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(!path.with_extension("toml.tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn save_refuses_invalid_config_and_keeps_old_file() {
        let dir = temp_dir("invalid");
        let path = dir.join("config.toml");
        Config::new("pbx.local", "1001").save(&path).unwrap();
        let before = std::fs::read_to_string(&path).unwrap();
        assert!(Config::new("servidor com espaço", "1001")
            .save(&path)
            .is_err());
        assert!(Config::new("pbx.local", "").save(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn no_password_means_no_password_key() {
        let text = Config::new("pbx.local", "1001").to_toml().unwrap();
        assert!(!text.contains("password"), "{text}");
    }

    #[test]
    fn example_is_valid() {
        Config::parse(EXAMPLE).unwrap();
    }

    #[test]
    fn rejects_unknown_fields_and_bad_values() {
        assert!(Config::parse(&format!("{MIN}\nfoo=1")).is_err());
        assert!(Config::parse("[account]\nserver=\"a b\"\nusername=\"1\"").is_err());
        assert!(Config::parse("[account]\nserver=\"a\"\nusername=\"1 2\"").is_err());
        assert!(Config::parse("[account]\nserver=\"sip:a@b\"\nusername=\"1\"").is_err());
        assert!(Config::parse(&format!("codecs=[\"\"]\n{MIN}")).is_err());
    }

    #[test]
    fn password_from_file_then_env() {
        let c =
            Config::parse("[account]\nserver=\"a\"\nusername=\"1\"\npassword=\"segredo\"").unwrap();
        assert_eq!(c.password().unwrap(), "segredo");
    }

    #[test]
    fn dial_uri_rules() {
        let c = Config::parse("[account]\nserver=\"pbx.local:5070\"\nusername=\"1001\"").unwrap();
        assert_eq!(c.dial_uri("1002").unwrap(), "sip:1002@pbx.local:5070");
        assert_eq!(c.dial_uri(" *97 ").unwrap(), "sip:*97@pbx.local:5070");
        assert_eq!(c.dial_uri("1#").unwrap(), "sip:1%23@pbx.local:5070");
        assert_eq!(c.dial_uri("sip:x@y.com").unwrap(), "sip:x@y.com");
        assert!(c.dial_uri("").is_err());
        assert!(c.dial_uri("10 02").is_err());
        assert!(c.dial_uri("1002>;x=y").is_err());
    }
}
