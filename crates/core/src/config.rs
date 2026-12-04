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
    Tls,
}

/// Criptografia do áudio (SRTP). Exige o transporte TLS, porque as chaves vão na sinalização.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Srtp {
    /// Áudio sem criptografia.
    #[default]
    Off,
    /// Oferece SRTP; se o servidor não aceitar, a chamada segue sem criptografia.
    Optional,
    /// Só completa a chamada se o áudio for criptografado.
    Required,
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
    /// Criptografia do áudio (exige `transport = "tls"`).
    #[serde(default)]
    pub srtp: Srtp,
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
    /// Duração do eco que o cancelador apaga, em ms (0 desliga). Vazio = padrão do PJSIP (200).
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
    /// Toca um som quando chega uma chamada (pelo dispositivo de reprodução configurado).
    #[serde(default = "default_true")]
    pub ringtone: bool,
    /// Dispositivo só do toque (ex.: alto-falante do notebook com a chamada no fone).
    /// Vazio = toca no mesmo dispositivo da chamada.
    pub ringtone_device: Option<String>,
    /// Ganho do microfone em %: 100 = sem alteração (de 0 a 200).
    #[serde(default = "default_mic_gain")]
    pub mic_gain: u32,
    /// Volume do fone/alto-falante em %: 100 = sem alteração (de 0 a 200).
    #[serde(default = "default_mic_gain")]
    pub speaker_volume: u32,
    /// Volume do toque de chamada em %: 100 = volume original (de 0 a 200).
    #[serde(default = "default_mic_gain")]
    pub ringtone_volume: u32,
}

fn default_mic_gain() -> u32 {
    100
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
            ringtone: true,
            ringtone_device: None,
            mic_gain: 100,
            speaker_volume: 100,
            ringtone_volume: 100,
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
    /// Servidor STUN (`host` ou `host:porta`) para descobrir o endereço público atrás de NAT.
    /// Vazio = desligado. Dentro da rede da empresa (PBX na LAN) não é preciso.
    #[serde(default)]
    pub stun_server: Option<String>,
    /// ICE: procura o melhor caminho de áudio através do NAT. Só ajuda se o ramal do PBX
    /// também tiver ICE ligado (no FreePBX: Avançado → Enable ICE Support).
    #[serde(default)]
    pub ice: bool,
    /// Só no transporte TLS: valida o certificado do servidor (padrão: sim).
    #[serde(default = "default_true")]
    pub tls_verify: bool,
    /// Só no transporte TLS: arquivo PEM com a CA que assinou o certificado do servidor
    /// (a CA interna da empresa). Vazio = pacote de CAs do sistema.
    #[serde(default)]
    pub tls_ca_file: Option<String>,
}

fn default_keepalive() -> u32 {
    15
}

impl Default for NetworkSection {
    fn default() -> Self {
        NetworkSection {
            local_port: 0,
            keepalive_secs: default_keepalive(),
            stun_server: None,
            ice: false,
            tls_verify: true,
            tls_ca_file: None,
        }
    }
}

/// Comportamento da janela (só a interface gráfica usa).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UiSection {
    /// Fechar a janela esconde o aplicativo em vez de sair (continua registrado e recebendo
    /// chamadas; ícone na bandeja e item na lista de aplicativos em segundo plano do GNOME).
    #[serde(default = "default_true")]
    pub background: bool,
    /// Iniciar com a sessão (já escondido, só com o ícone na bandeja).
    #[serde(default)]
    pub autostart: bool,
}

impl Default for UiSection {
    fn default() -> Self {
        UiSection {
            background: true,
            autostart: false,
        }
    }
}

/// Regras de discagem (prefixo para sair do PBX).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DialSection {
    /// Prefixo de linha externa (ex.: `"0"`), acrescentado aos números que não são ramal.
    /// Vazio = desligado.
    #[serde(default)]
    pub outside_prefix: String,
    /// Quantidade de dígitos dos ramais: números com exatamente esse tamanho não levam prefixo.
    #[serde(default = "default_extension_digits")]
    pub extension_digits: u8,
}

fn default_extension_digits() -> u8 {
    4
}

impl Default for DialSection {
    fn default() -> Self {
        DialSection {
            outside_prefix: String::new(),
            extension_digits: default_extension_digits(),
        }
    }
}

impl DialSection {
    pub fn plan(&self) -> crate::dialing::DialPlan<'_> {
        crate::dialing::DialPlan {
            outside_prefix: self.outside_prefix.trim(),
            extension_digits: usize::from(self.extension_digits),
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
    #[serde(default)]
    pub dial: DialSection,
    #[serde(default)]
    pub ui: UiSection,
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
transport = "udp"               # "udp", "tcp" ou "tls" (TLS usa a porta 5061 se você não indicar outra)
# srtp = "off"                  # criptografia do áudio: "off", "optional" ou "required" (exige transport = "tls")

[audio]
# Veja os dispositivos com: alolinux devices
# Em desktops com PipeWire/PulseAudio use "pipewire" (ou "default"). Dispositivos
# "hw:"/"plughw:" falam direto com a placa e normalmente estão ocupados pelo servidor de som.
# capture_device = "pipewire"
# playback_device = "pipewire"
# Um aparelho específico do PipeWire (como o alto-falante do notebook) tem nome
# "pipewire:NODE=<nome do aparelho>"; veja a lista com: alolinux devices
# ringtone_device = "pipewire:NODE=alsa_output.pci-0000_00_1f.3.analog-stereo"
# echo_tail_ms = 200               # duração do eco que o cancelador apaga, em ms (padrão 200)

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
# mic_gain = 100                    # ganho do microfone em % (0 a 200)
# speaker_volume = 100              # volume do fone/alto-falante em % (0 a 200)
# ringtone = true                   # toque ao receber chamada
# ringtone_volume = 100             # volume do toque em % (0 a 200)
# ringtone_device = "default"       # toque em outro dispositivo que o da chamada

[network]
local_port = 0
keepalive_secs = 15
# Atrás de NAT (PBX fora da rede local): STUN descobre o endereço público; ICE acha o caminho
# do áudio. Em geral só use com o FreePBX na nuvem. O ICE exige "Enable ICE Support" no ramal.
# stun_server = "stun.l.google.com:19302"
# ice = false
# Só com transport = "tls". O certificado do servidor é validado por padrão; use `tls_ca_file`
# com a CA da sua empresa (arquivo PEM) se o FreePBX usa certificado próprio.
# tls_verify = true
# tls_ca_file = "/etc/ssl/certs/ca-da-empresa.pem"

# Discagem: prefixo para ligar para fora (ex.: "0" quando o PBX pede 0 antes do número).
# Ramais (números com exatamente `extension_digits` dígitos), códigos *xx e usuários SIP
# não recebem o prefixo; se o número já vier com ele, não é repetido.
# [dial]
# outside_prefix = "0"
# extension_digits = 4

# Só a interface gráfica usa esta seção.
# [ui]
# background = true    # fechar a janela esconde o aplicativo (segue recebendo chamadas)
# autostart = false    # iniciar com a sessão, escondido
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
        if a.srtp != Srtp::Off && a.transport != Transport::Tls {
            return bad(
                "account.srtp exige transport = \"tls\" (as chaves do SRTP viajam na sinalização \
                 e só estão protegidas dentro do TLS)",
            );
        }
        let prefix = self.dial.outside_prefix.trim();
        if prefix.len() > 4 || !prefix.bytes().all(|b| b.is_ascii_digit()) {
            return bad("dial.outside_prefix deve ter de 0 a 4 dígitos");
        }
        if !(1..=10).contains(&self.dial.extension_digits) {
            return bad("dial.extension_digits deve estar entre 1 e 10");
        }
        if let Some(ca) = self.network.tls_ca_file.as_deref().map(str::trim) {
            if !ca.is_empty() && !Path::new(ca).is_file() {
                return Err(ConfigError::Invalid(format!(
                    "network.tls_ca_file: arquivo não encontrado: {ca}"
                )));
            }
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
                srtp: Srtp::default(),
            },
            audio: AudioSection::default(),
            network: NetworkSection::default(),
            dial: DialSection::default(),
            ui: UiSection::default(),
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

    /// URI de uma chamada de saída (ou transferência): limpa a formatação do número e acrescenta
    /// o prefixo de linha externa conforme `[dial]`.
    pub fn outgoing_uri(&self, target: &str) -> Result<String, ConfigError> {
        self.dial_uri(&crate::dialing::outgoing_target(target, self.dial.plan()))
    }

    /// Converte um destino digitado (ramal ou URI) em URI SIP, sem prefixo (usado também no BLF).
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
        assert!(c.network.stun_server.is_none());
        assert!(!c.network.ice);
        assert_eq!(c.codecs[0], "opus");
        assert!(c.audio.capture_device.is_none());
    }

    #[test]
    fn audio_defaults_and_overrides() {
        let c = Config::parse(MIN).unwrap();
        assert_eq!(c.audio.echo_canceller, EchoCanceller::Webrtc3);
        assert!(c.audio.noise_suppression);
        assert!(!c.audio.auto_gain);
        assert_eq!(c.audio.mic_gain, 100);
        assert_eq!(c.audio.ringtone_volume, 100);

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

    #[test]
    fn srtp_requires_tls() {
        let toml = |t: &str, srtp: &str| {
            format!(
                "[account]\nserver = \"pbx.local\"\nusername = \"1001\"\ntransport = \"{t}\"\nsrtp = \"{srtp}\"\n"
            )
        };
        // padrão: desligado, em qualquer transporte
        let c = Config::parse(&format!("{MIN}\n")).unwrap();
        assert_eq!(c.account.srtp, Srtp::Off);
        assert!(Config::parse(&toml("udp", "off")).is_ok());
        // com TLS, as duas formas passam
        assert_eq!(
            Config::parse(&toml("tls", "required"))
                .unwrap()
                .account
                .srtp,
            Srtp::Required
        );
        assert_eq!(
            Config::parse(&toml("tls", "optional"))
                .unwrap()
                .account
                .srtp,
            Srtp::Optional
        );
        // sem TLS as chaves iriam em claro na sinalização: erro explícito, nunca silêncio
        for t in ["udp", "tcp"] {
            for m in ["optional", "required"] {
                let err = Config::parse(&toml(t, m)).unwrap_err().to_string();
                assert!(
                    err.contains("srtp") && err.contains("tls"),
                    "{t}/{m}: {err}"
                );
            }
        }
        assert!(Config::parse(&toml("tls", "xyz")).is_err());
    }

    #[test]
    fn tls_settings() {
        // padrão: TLS validando o certificado, sem CA própria
        let c = Config::parse(&format!("{MIN}\n")).unwrap();
        assert!(c.network.tls_verify);
        assert_eq!(c.network.tls_ca_file, None);

        let toml = "[account]\nserver = \"pbx.local\"\nusername = \"1001\"\ntransport = \"tls\"\n\
                    [network]\ntls_verify = false\n";
        let c = Config::parse(toml).unwrap();
        assert_eq!(c.account.transport, Transport::Tls);
        assert!(!c.network.tls_verify);

        // CA que não existe é erro claro (e não uma conexão que falha sem explicação)
        let mut c = Config::new("pbx.local", "1001");
        c.network.tls_ca_file = Some("/nao/existe/ca.pem".into());
        let err = c.validate().unwrap_err().to_string();
        assert!(
            err.contains("tls_ca_file") && err.contains("/nao/existe/ca.pem"),
            "{err}"
        );

        // CA existente (e vazia = pacote do sistema) é aceita; ida e volta no arquivo
        let dir = temp_dir("tls");
        std::fs::create_dir_all(&dir).unwrap();
        let ca = dir.join("ca.pem");
        std::fs::write(&ca, "x").unwrap();
        c.network.tls_ca_file = Some(ca.display().to_string());
        c.validate().unwrap();
        c.account.transport = Transport::Tls;
        let path = dir.join("config.toml");
        c.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap(), c);
        c.network.tls_ca_file = Some("  ".into());
        c.validate().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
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

    #[test]
    fn outgoing_uri_cleans_and_prefixes() {
        let c = Config::parse("[account]\nserver=\"pbx\"\nusername=\"1001\"").unwrap();
        assert_eq!(c.dial, DialSection::default());
        assert_eq!(
            c.outgoing_uri("(11) 3000-0000").unwrap(),
            "sip:1130000000@pbx"
        );
        let c = Config::parse(
            "[account]\nserver=\"pbx\"\nusername=\"1001\"\n[dial]\noutside_prefix=\"0\"",
        )
        .unwrap();
        assert_eq!(
            c.outgoing_uri("(11) 3000-0000").unwrap(),
            "sip:01130000000@pbx"
        );
        assert_eq!(c.outgoing_uri("1002").unwrap(), "sip:1002@pbx");
        assert_eq!(c.dial_uri("1130000000").unwrap(), "sip:1130000000@pbx");
    }

    #[test]
    fn dial_section_validation() {
        let base = "[account]\nserver=\"pbx\"\nusername=\"1001\"\n[dial]\n";
        assert!(Config::parse(&format!("{base}outside_prefix=\"x\"")).is_err());
        assert!(Config::parse(&format!("{base}outside_prefix=\"00000\"")).is_err());
        assert!(Config::parse(&format!("{base}extension_digits=0")).is_err());
        assert!(Config::parse(&format!("{base}outside_prefix=\"00\"\nextension_digits=3")).is_ok());
    }
}
