//! Wrapper seguro sobre o PJSIP (`pjsua`).
//!
//! - Só pode existir **um** [`Endpoint`] por processo (o pjsua tem estado global).
//! - Os callbacks do PJSIP rodam em threads dele e só **enviam [`Event`]s** por um canal.
//! - A API do pjsua é thread-safe; cada thread Rust que a chama é registrada automaticamente.

mod error;
mod event;
mod pipewire;
mod pjstr;

pub use error::{Error, Result};
pub use event::{
    parse_message_summary, AccountId, BuddyId, BuddyState, CallId, CallState, Event, MediaStatus,
    MwiSummary, ReconnectCause,
};

use error::check;
use pjstr::{from_pj, to_pj};
use pjsua_sys as sys;
use std::cell::UnsafeCell;
use std::collections::HashMap;
use std::ffi::{c_char, c_long, CString};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Mutex;

static TX: Mutex<Option<Sender<Event>>> = Mutex::new(None);
static IN_USE: AtomicBool = AtomicBool::new(false);
/// Aparelhos do PipeWire registrados no ALSA do PJSIP nesta inicialização.
static PW_NODES: Mutex<Vec<pipewire::Node>> = Mutex::new(Vec::new());

pub use pipewire::NODE_PREFIX as PIPEWIRE_NODE_PREFIX;
pub use pipewire::{output_volume as pipewire_output_volume, OutputVolume};

fn emit(ev: Event) {
    if let Ok(guard) = TX.lock() {
        if let Some(tx) = guard.as_ref() {
            let _ = tx.send(ev);
        }
    }
}

/// Registra a thread atual no PJSIP (obrigatório para threads não criadas por ele).
fn register_current_thread() {
    thread_local! {
        static DESC: UnsafeCell<sys::pj_thread_desc> = const { UnsafeCell::new([0; 64]) };
    }
    // SAFETY: só é chamada depois de pjsua_create (pj_init feito); o descritor é
    // thread-local e vive tanto quanto a thread, como o PJSIP exige.
    unsafe {
        if sys::pj_thread_is_registered() != 0 {
            return;
        }
        DESC.with(|d| {
            let mut th: *mut sys::pj_thread_t = ptr::null_mut();
            sys::pj_thread_register(c"alolinux".as_ptr(), d.get() as *mut c_long, &mut th);
        });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Transport {
    #[default]
    Udp,
    Tcp,
    /// SIP sobre TLS (porta padrão 5061), com validação do certificado do servidor.
    Tls,
}

impl Transport {
    fn raw(self) -> sys::pjsip_transport_type_e {
        match self {
            Transport::Udp => sys::pjsip_transport_type_e_PJSIP_TRANSPORT_UDP,
            Transport::Tcp => sys::pjsip_transport_type_e_PJSIP_TRANSPORT_TCP,
            Transport::Tls => sys::pjsip_transport_type_e_PJSIP_TRANSPORT_TLS,
        }
    }
}

/// Pacotes de certificados de autoridades (CA) do sistema, na ordem em que são procurados:
/// Debian/Ubuntu, Fedora/RHEL, openSUSE.
const SYSTEM_CA_BUNDLES: [&str; 3] = [
    "/etc/ssl/certs/ca-certificates.crt",
    "/etc/pki/tls/certs/ca-bundle.crt",
    "/etc/ssl/ca-bundle.pem",
];

/// Escolhe o arquivo de CAs: o do usuário, se houver, senão o primeiro pacote do sistema que existir.
fn pick_ca_file(custom: Option<&str>, exists: impl Fn(&str) -> bool) -> Option<String> {
    match custom.map(str::trim).filter(|c| !c.is_empty()) {
        Some(c) => Some(c.to_string()),
        None => SYSTEM_CA_BUNDLES
            .iter()
            .find(|p| exists(p))
            .map(|p| p.to_string()),
    }
}

/// Criptografia do áudio (SRTP, chaves trocadas na sinalização por SDES).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Srtp {
    /// Áudio sem criptografia.
    #[default]
    Off,
    /// Oferece SRTP; se o outro lado não aceitar, a chamada segue sem criptografia.
    Optional,
    /// Só completa a chamada se o áudio for criptografado.
    Required,
}

impl Srtp {
    fn raw(self) -> sys::pjmedia_srtp_use {
        match self {
            Srtp::Off => sys::pjmedia_srtp_use_PJMEDIA_SRTP_DISABLED,
            Srtp::Optional => sys::pjmedia_srtp_use_PJMEDIA_SRTP_OPTIONAL,
            Srtp::Required => sys::pjmedia_srtp_use_PJMEDIA_SRTP_MANDATORY,
        }
    }
}

/// Algoritmo de cancelamento de eco (medido em `tests/echo_processing.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EchoAlgorithm {
    /// Speex AEC (padrão do PJSIP): eco + denoise do pré-processador Speex, **sempre ligado**
    /// (a flag `noise_suppression` não o afeta). Sem controle de ganho.
    #[default]
    Speex,
    /// WebRTC AEC (antigo): eco + supressão de ruído (a flag `noise_suppression` liga).
    Webrtc,
    /// WebRTC AEC3: eco + supressão de ruído (~12 dB, ligada pela flag) + ganho automático opcional.
    Webrtc3,
}

/// Agressividade da supressão do **eco** (modo NLP). Só afeta o `Webrtc` antigo; não controla ruído.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EchoAggressiveness {
    #[default]
    Default,
    Conservative,
    Moderate,
    Aggressive,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EchoConfig {
    pub algorithm: EchoAlgorithm,
    /// Supressão de ruído (só tem efeito com `Webrtc` e `Webrtc3`; o Speex sempre suprime).
    pub noise_suppression: bool,
    pub aggressiveness: EchoAggressiveness,
    /// Controle automático de ganho (só tem efeito com `Webrtc3`).
    pub auto_gain: bool,
}

impl EchoConfig {
    /// Valor de `ec_options` do PJSIP. Sempre inclui `USE_SW_ECHO` (os dispositivos ALSA
    /// não têm cancelador de eco próprio).
    pub fn options(&self) -> u32 {
        let mut o = match self.algorithm {
            EchoAlgorithm::Speex => sys::pjmedia_echo_flag_PJMEDIA_ECHO_SPEEX,
            EchoAlgorithm::Webrtc => sys::pjmedia_echo_flag_PJMEDIA_ECHO_WEBRTC,
            EchoAlgorithm::Webrtc3 => sys::pjmedia_echo_flag_PJMEDIA_ECHO_WEBRTC_AEC3,
        } | sys::pjmedia_echo_flag_PJMEDIA_ECHO_USE_SW_ECHO;
        if self.noise_suppression {
            o |= sys::pjmedia_echo_flag_PJMEDIA_ECHO_USE_NOISE_SUPPRESSOR;
        }
        if self.auto_gain {
            o |= sys::pjmedia_echo_flag_PJMEDIA_ECHO_USE_GAIN_CONTROLLER;
        }
        o | match self.aggressiveness {
            EchoAggressiveness::Default => {
                sys::pjmedia_echo_flag_PJMEDIA_ECHO_AGGRESSIVENESS_DEFAULT
            }
            EchoAggressiveness::Conservative => {
                sys::pjmedia_echo_flag_PJMEDIA_ECHO_AGGRESSIVENESS_CONSERVATIVE
            }
            EchoAggressiveness::Moderate => {
                sys::pjmedia_echo_flag_PJMEDIA_ECHO_AGGRESSIVENESS_MODERATE
            }
            EchoAggressiveness::Aggressive => {
                sys::pjmedia_echo_flag_PJMEDIA_ECHO_AGGRESSIVENESS_AGGRESSIVE
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct EndpointConfig {
    pub transport: Transport,
    /// Só no TLS: valida o certificado do servidor (padrão: sim). Desligar deixa a conexão
    /// cifrada, mas aceita qualquer servidor (vulnerável a quem se passar por ele).
    pub tls_verify: bool,
    /// Só no TLS: arquivo PEM com a CA que assinou o certificado do servidor (ex.: a CA interna
    /// da empresa). Vazio = pacote de CAs do sistema.
    pub tls_ca_file: Option<String>,
    /// Porta SIP local (0 = porta efêmera).
    pub local_port: u16,
    /// Servidor STUN (`host` ou `host:porta`) para descobrir o endereço público (NAT).
    /// Se não responder, o pjsua segue sem ele (não impede de registrar).
    pub stun_server: Option<String>,
    /// ICE: tenta achar um caminho de áudio direto através do NAT (exige ICE no ramal do PBX).
    pub ice: bool,
    /// Ordem de preferência dos codecs (ex.: `["opus", "G722", "PCMA", "PCMU"]`).
    /// Os codecs não listados ficam desabilitados. Vazio = padrão do PJSIP.
    pub codecs: Vec<String>,
    /// Dispositivo de captura: id numérico ou parte do nome (veja [`Endpoint::audio_devices`]).
    pub capture_device: Option<String>,
    pub playback_device: Option<String>,
    /// Dispositivo de reprodução só para o toque de chamada (mesma sintaxe de `playback_device`).
    /// `None` = toca no mesmo dispositivo da chamada.
    pub ringtone_device: Option<String>,
    /// Usa dispositivo de áudio nulo (sem placa de som): útil em testes e servidores.
    pub null_audio: bool,
    /// Desliga a detecção de voz (envia RTP continuamente, mesmo em silêncio).
    pub no_vad: bool,
    /// Tamanho do cancelador de eco em ms (`None` = padrão do PJSIP; `Some(0)` = desligado).
    pub echo_tail_ms: Option<u32>,
    /// Algoritmo de eco e processamento de ruído.
    pub echo: EchoConfig,
    /// 0..=5 (1 = só erros). Os logs vão para o stdout do processo.
    pub log_level: u32,
    pub user_agent: String,
}

impl Default for EndpointConfig {
    fn default() -> Self {
        EndpointConfig {
            transport: Transport::Udp,
            tls_verify: true,
            tls_ca_file: None,
            local_port: 0,
            stun_server: None,
            ice: false,
            codecs: Vec::new(),
            capture_device: None,
            playback_device: None,
            ringtone_device: None,
            null_audio: false,
            no_vad: false,
            echo_tail_ms: None,
            echo: EchoConfig::default(),
            log_level: 1,
            user_agent: concat!("SuperAloLinux/", env!("CARGO_PKG_VERSION")).to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AccountConfig {
    pub username: String,
    pub password: String,
    /// Servidor: `host` ou `host:porta`.
    pub server: String,
    pub display_name: Option<String>,
    pub transport: Transport,
    /// Criptografia do áudio. As chaves vão na sinalização, então o pjsua só usa SRTP quando
    /// o transporte é TLS (com UDP/TCP ele oferece áudio aberto ou, em `Required`, recusa).
    pub srtp: Srtp,
    /// Validade do registro, em segundos.
    pub reg_timeout_secs: u32,
    /// Intervalo do keep-alive (NAT), em segundos (0 = desligado).
    pub keepalive_secs: u32,
}

impl AccountConfig {
    pub fn new(
        username: impl Into<String>,
        password: impl Into<String>,
        server: impl Into<String>,
    ) -> Self {
        AccountConfig {
            username: username.into(),
            password: password.into(),
            server: server.into(),
            display_name: None,
            transport: Transport::Udp,
            srtp: Srtp::Off,
            reg_timeout_secs: 300,
            keepalive_secs: 15,
        }
    }

    fn id_uri(&self) -> String {
        let uri = format!("sip:{}@{}", self.username, self.server);
        match &self.display_name {
            Some(name) if !name.is_empty() => {
                format!("\"{}\" <{uri}>", name.replace(['"', '\\'], ""))
            }
            _ => format!("<{uri}>"),
        }
    }

    fn reg_uri(&self) -> String {
        match self.transport {
            Transport::Udp => format!("sip:{}", self.server),
            Transport::Tcp => format!("sip:{};transport=tcp", self.server),
            Transport::Tls => format!("sip:{};transport=tls", self.server),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioDevice {
    pub id: i32,
    /// Nome ALSA (o que vai no `config.toml`).
    pub name: String,
    /// Nome amigável, para aparelhos do PipeWire (ex.: "Áudio interno Estéreo analógico").
    pub description: Option<String>,
    pub driver: String,
    pub inputs: u32,
    pub outputs: u32,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CallStats {
    pub rx_packets: u32,
    pub tx_packets: u32,
    pub rx_lost: i32,
    /// Pacotes nossos que o outro lado diz ter perdido (vem dos relatórios RTCP dele).
    pub tx_lost: i32,
    /// Tempo de ida e volta até o outro lado, em ms. `None` até chegar o primeiro relatório
    /// RTCP (alguns segundos depois do início da chamada).
    pub rtt_ms: Option<f64>,
    /// Oscilação (jitter) do áudio que recebemos, em ms.
    pub rx_jitter_ms: f64,
    /// Oscilação do áudio que enviamos, medida pelo outro lado, em ms.
    pub tx_jitter_ms: f64,
    /// Codec negociado, ex.: `opus/48000`, `PCMU/8000`.
    pub codec: Option<String>,
    /// Conjunto de cifras do SRTP em uso (ex.: `AES_CM_128_HMAC_SHA1_80`); `None` = áudio aberto.
    pub srtp: Option<String>,
}

/// Dono do estado global do pjsua. Ao sair de escopo, destrói o pjsua.
pub struct Endpoint {
    /// Toque de chamada em execução (gerador de tom ligado ao dispositivo de som).
    ring: Mutex<Option<RingPort>>,
    /// Dispositivo próprio do toque, já resolvido na inicialização (`None` = o da chamada).
    ring_device: Option<i32>,
    /// Volume do toque (1.0 = volume original, até [`MAX_RING_VOLUME`]), em bits de `f32`.
    ring_volume: std::sync::atomic::AtomicU32,
    /// Teste do microfone (medidor de nível) em andamento.
    mic: Mutex<Option<MicMonitor>>,
    /// Ganho do microfone (1.0 = sem alteração) e estado do mudo; juntos definem o nível do slot 0.
    mic_gain: std::sync::atomic::AtomicU32,
    mic_muted: AtomicBool,
    /// Transporte único criado na inicialização. As contas ficam presas a ele: sem isso o PJSIP
    /// manda SUBSCRIBE/INVITE por UDP quando a URI não diz o transporte (e derruba o processo
    /// numa asserção interna se o UDP não existe).
    transport_id: sys::pjsua_transport_id,
    /// Gravadores WAV abertos, um por chamada sendo gravada.
    recorders: Mutex<HashMap<CallId, sys::pjsua_recorder_id>>,
}

impl Endpoint {
    /// Cria, inicializa e inicia o pjsua. Retorna também o canal de eventos.
    pub fn new(cfg: EndpointConfig) -> Result<(Endpoint, Receiver<Event>)> {
        if IN_USE.swap(true, Ordering::SeqCst) {
            return Err(Error::msg("criar endpoint", "já existe um Endpoint ativo"));
        }
        let (tx, rx) = channel();
        *TX.lock().unwrap() = Some(tx);

        // SAFETY: sequência de inicialização documentada do pjsua; ver `init`.
        let result = unsafe { init(&cfg) };
        match result {
            Ok(transport_id) => Ok((
                Endpoint {
                    ring: Mutex::new(None),
                    ring_volume: std::sync::atomic::AtomicU32::new(1.0f32.to_bits()),
                    mic: Mutex::new(None),
                    mic_gain: std::sync::atomic::AtomicU32::new(1.0f32.to_bits()),
                    mic_muted: AtomicBool::new(false),
                    // Nome que não resolve: o toque cai no dispositivo da chamada.
                    // SAFETY: o pjsua acabou de ser iniciado.
                    ring_device: cfg.ringtone_device.as_deref().and_then(|spec| unsafe {
                        enum_audio_devices()
                            .and_then(|d| resolve_device(&d, spec, false))
                            .ok()
                    }),
                    transport_id,
                    recorders: Mutex::new(HashMap::new()),
                },
                rx,
            )),
            Err(e) => {
                *TX.lock().unwrap() = None;
                IN_USE.store(false, Ordering::SeqCst);
                Err(e)
            }
        }
    }

    /// Versão do PJSIP linkado.
    pub fn pjsip_version() -> String {
        // SAFETY: retorna string estática.
        unsafe { std::ffi::CStr::from_ptr(sys::pj_get_version()) }
            .to_string_lossy()
            .into_owned()
    }

    pub fn add_account(&self, cfg: &AccountConfig) -> Result<AccountId> {
        register_current_thread();
        let id = cfg.id_uri();
        let reg = cfg.reg_uri();
        // No TLS, o primeiro Route da conta diz ao pjsua que a sinalização é segura (nível 1).
        // Sem isso ele não acha `;transport=tls` na URI de destino e recusa o SRTP com
        // PJSIP_ESESSIONINSECURE, mesmo estando em TLS.
        let tls_proxy = format!("sip:{};transport=tls;lr", cfg.server);
        // SAFETY: as strings (`id`, `reg`, cfg.*) vivem até o fim da chamada, e o pjsua copia a config.
        unsafe {
            let mut acc: sys::pjsua_acc_config = std::mem::zeroed();
            sys::pjsua_acc_config_default(&mut acc);
            acc.id = to_pj(&id);
            acc.reg_uri = to_pj(&reg);
            acc.reg_timeout = cfg.reg_timeout_secs;
            acc.ka_interval = cfg.keepalive_secs;
            acc.mwi_enabled = 1;
            // NAT: o servidor diz (Via `received`/`rport`) o endereço visto de fora, e o pjsua
            // passa a usá-lo no Contact, no Via e no SDP. É o que faz o áudio voltar atrás de NAT.
            acc.allow_contact_rewrite = 1;
            acc.allow_via_rewrite = 1;
            acc.allow_sdp_nat_rewrite = 1;
            // Só IPv4 na mídia: com ICE o pjsua oferecia um IPv6 link-local (`fe80::`) como
            // endereço principal, que nenhum PBX alcança.
            acc.ipv6_media_use = sys::pjsua_ipv6_use_PJSUA_IPV6_DISABLED;
            // O ritmo das tentativas é do `alolinux-core` (espera crescente, sem insistir em
            // senha errada). O retry do pjsua fica só como DETECTOR: quando a conexão TCP/TLS
            // cai, ele registra de novo 1 s depois e o resultado (falha) chega como evento.
            // Com `reg_retry_interval = 0` ele não reage à queda e ficaríamos "registrados"
            // com a conexão morta. As tentativas seguintes dele (a cada hora) não atrapalham.
            acc.reg_first_retry_interval = 1;
            acc.reg_retry_interval = 3600;
            acc.reg_retry_random_interval = 0;
            acc.transport_id = self.transport_id;
            if cfg.transport == Transport::Tls {
                acc.proxy_cnt = 1;
                acc.proxy[0] = to_pj(&tls_proxy);
            }
            acc.use_srtp = cfg.srtp.raw();
            // 1 = as chaves só trafegam por TLS (o padrão do pjsua; nunca afrouxar isto).
            acc.srtp_secure_signaling = 1;
            acc.cred_count = 1;
            let cred = &mut acc.cred_info[0];
            cred.realm = to_pj("*");
            cred.scheme = to_pj("digest");
            cred.username = to_pj(&cfg.username);
            cred.data_type = sys::pjsip_cred_data_type_PJSIP_CRED_DATA_PLAIN_PASSWD as i32;
            cred.data = to_pj(&cfg.password);

            let mut acc_id: sys::pjsua_acc_id = -1;
            check(sys::pjsua_acc_add(&acc, 1, &mut acc_id), "registrar conta")?;
            Ok(acc_id)
        }
    }

    /// Pede um novo REGISTER agora. Falha (`Object is busy`) se já houver um em andamento.
    pub fn reregister(&self, acc_id: AccountId) -> Result<()> {
        register_current_thread();
        // SAFETY: chamada simples com id.
        check(
            unsafe { sys::pjsua_acc_set_registration(acc_id, 1) },
            "registrar de novo",
        )
    }

    pub fn remove_account(&self, acc_id: AccountId) -> Result<()> {
        register_current_thread();
        // SAFETY: chamada simples com id.
        check(unsafe { sys::pjsua_acc_del(acc_id) }, "remover conta")
    }

    /// Passa a monitorar um ramal (BLF): assina `presence` e `dialog`. Os resultados chegam
    /// como `Event::Buddy`. `uri` é a URI SIP completa do ramal.
    pub fn watch(&self, acc_id: AccountId, uri: &str) -> Result<BuddyId> {
        register_current_thread();
        let c = CString::new(uri).map_err(|_| Error::msg("monitorar", "URI contém NUL"))?;
        // SAFETY: `uri` vive durante a chamada e o pjsua copia a config.
        unsafe {
            check(sys::pjsua_verify_sip_url(c.as_ptr()), "URI SIP inválida")?;
            let mut cfg: sys::pjsua_buddy_config = std::mem::zeroed();
            sys::pjsua_buddy_config_default(&mut cfg);
            cfg.uri = to_pj(uri);
            cfg.acc_id = acc_id;
            // O pjsua só admite uma assinatura por contato: usa `dialog` (dialog-info), que
            // distingue livre/tocando/em chamada, ao contrário de `presence`.
            cfg.subscribe = 0;
            cfg.subscribe_dlg_event = 1;
            let mut id: sys::pjsua_buddy_id = -1;
            check(sys::pjsua_buddy_add(&cfg, &mut id), "monitorar ramal")?;
            Ok(id)
        }
    }

    pub fn unwatch(&self, buddy_id: BuddyId) -> Result<()> {
        register_current_thread();
        // SAFETY: chamada simples com id.
        check(
            unsafe { sys::pjsua_buddy_del(buddy_id) },
            "parar de monitorar",
        )
    }

    pub fn make_call(&self, acc_id: AccountId, uri: &str) -> Result<CallId> {
        register_current_thread();
        let c = CString::new(uri).map_err(|_| Error::msg("discar", "URI contém NUL"))?;
        // SAFETY: `c` termina em NUL; `uri` vive durante a chamada.
        unsafe {
            check(sys::pjsua_verify_sip_url(c.as_ptr()), "URI SIP inválida")?;
            let dst = to_pj(uri);
            let mut call_id: sys::pjsua_call_id = -1;
            check(
                sys::pjsua_call_make_call(
                    acc_id,
                    &dst,
                    ptr::null(),
                    ptr::null_mut(),
                    ptr::null(),
                    &mut call_id,
                ),
                "discar",
            )?;
            Ok(call_id)
        }
    }

    /// Atende (200) ou responde com outro código (ex.: 486 ocupado, 603 recusar).
    pub fn answer(&self, call_id: CallId, code: u16) -> Result<()> {
        register_current_thread();
        // SAFETY: ponteiros opcionais nulos são permitidos.
        check(
            unsafe { sys::pjsua_call_answer(call_id, code as u32, ptr::null(), ptr::null()) },
            "atender",
        )
    }

    pub fn hangup(&self, call_id: CallId) -> Result<()> {
        register_current_thread();
        // SAFETY: código 0 = padrão do pjsua.
        check(
            unsafe { sys::pjsua_call_hangup(call_id, 0, ptr::null(), ptr::null()) },
            "desligar",
        )
    }

    pub fn hangup_all(&self) {
        register_current_thread();
        // SAFETY: sem argumentos.
        unsafe { sys::pjsua_call_hangup_all() }
    }

    /// Coloca a chamada em espera (re-INVITE `sendonly`).
    pub fn hold(&self, call_id: CallId) -> Result<()> {
        register_current_thread();
        // SAFETY: msg_data opcional nulo.
        check(
            unsafe { sys::pjsua_call_set_hold(call_id, ptr::null()) },
            "colocar em espera",
        )
    }

    /// Retoma uma chamada em espera por nós.
    pub fn resume(&self, call_id: CallId) -> Result<()> {
        register_current_thread();
        // SAFETY: a flag UNHOLD é o jeito documentado de retomar.
        check(
            unsafe {
                sys::pjsua_call_reinvite(
                    call_id,
                    sys::pjsua_call_flag_PJSUA_CALL_UNHOLD,
                    ptr::null(),
                )
            },
            "retomar chamada",
        )
    }

    /// Transferência cega: pede ao outro lado que ligue para `uri` (REFER).
    pub fn transfer(&self, call_id: CallId, uri: &str) -> Result<()> {
        register_current_thread();
        let c = CString::new(uri).map_err(|_| Error::msg("transferir", "URI contém NUL"))?;
        // SAFETY: `c` termina em NUL; `uri` vive durante a chamada.
        unsafe {
            check(sys::pjsua_verify_sip_url(c.as_ptr()), "URI SIP inválida")?;
            let dst = to_pj(uri);
            check(
                sys::pjsua_call_xfer(call_id, &dst, ptr::null()),
                "transferir",
            )
        }
    }

    /// Transferência assistida: `call_id` (a chamada que será transferida, em espera) passa a
    /// falar com quem está em `dest_call_id` (a chamada de consulta) — REFER com Replaces.
    pub fn transfer_attended(&self, call_id: CallId, dest_call_id: CallId) -> Result<()> {
        register_current_thread();
        // SAFETY: ids de chamada; o PJSIP valida se existem.
        check(
            unsafe { sys::pjsua_call_xfer_replaces(call_id, dest_call_id, 0, ptr::null()) },
            "transferir (assistida)",
        )
    }

    /// Grava a conversa em `path` (WAV mono, os dois lados misturados). O arquivo é criado ou
    /// sobrescrito, e só fica completo (cabeçalho) depois de [`Endpoint::stop_recording`].
    pub fn start_recording(&self, call_id: CallId, path: &Path) -> Result<()> {
        register_current_thread();
        let err = |m: &str| Error::msg("gravar", m);
        if call_info_safe(call_id).is_none() {
            return Err(err("a chamada não existe mais"));
        }
        let mut recorders = self.recorders.lock().unwrap();
        if recorders.contains_key(&call_id) {
            return Err(err("a chamada já está sendo gravada"));
        }
        let name =
            CString::new(path.as_os_str().as_bytes()).map_err(|_| err("caminho contém NUL"))?;
        let bytes = name.as_bytes();
        let filename = sys::pj_str_t {
            ptr: name.as_ptr() as *mut c_char,
            slen: bytes.len() as _,
        };
        let mut id: sys::pjsua_recorder_id = -1;
        // SAFETY: `name` vive durante a chamada; o pjsua copia o nome ao abrir o arquivo.
        check(
            unsafe { sys::pjsua_recorder_create(&filename, 0, ptr::null_mut(), 0, 0, &mut id) },
            "gravar",
        )?;
        recorders.insert(call_id, id);
        // SAFETY: `id` acabou de ser criado e o cadeado impede que seja destruído agora.
        unsafe { connect_recorder(call_id, id) };
        Ok(())
    }

    /// Reavalia as ligações do gravador com o estado atual da mídia. Chamar a cada
    /// `Event::MediaState`: a espera desliga o microfone e a chamada da gravação (senão uma
    /// conversa paralela entraria no arquivo), e a retomada pode trocar a porta da chamada.
    pub fn sync_recording(&self, call_id: CallId) {
        register_current_thread();
        if let Some(&id) = self.recorders.lock().unwrap().get(&call_id) {
            // SAFETY: o cadeado impede que o gravador seja destruído agora.
            unsafe { connect_recorder(call_id, id) };
        }
    }

    /// Termina a gravação. O arquivo é fechado pelo conference bridge no ciclo seguinte (alguns
    /// milissegundos). `false` se a chamada não estava sendo gravada.
    pub fn stop_recording(&self, call_id: CallId) -> bool {
        register_current_thread();
        match self.recorders.lock().unwrap().remove(&call_id) {
            Some(id) => {
                // SAFETY: o id saiu do mapa, então é destruído uma única vez.
                unsafe { sys::pjsua_recorder_destroy(id) };
                true
            }
            None => false,
        }
    }

    /// Envia dígitos DTMF (`0-9 * # A-D`) por RFC 4733.
    pub fn send_dtmf(&self, call_id: CallId, digits: &str) -> Result<()> {
        register_current_thread();
        if !valid_dtmf(digits) {
            return Err(Error::msg("DTMF", "dígitos inválidos (use 0-9 * # A-D)"));
        }
        let d = to_pj(digits);
        // SAFETY: `digits` vive durante a chamada.
        check(unsafe { sys::pjsua_call_dial_dtmf(call_id, &d) }, "DTMF")
    }

    /// Liga (`Some`) ou desliga (`None`) o toque de chamada. Trocar de toque troca o som;
    /// repetir o mesmo não faz nada. O som sai pelo dispositivo de reprodução em uso.
    pub fn set_ringtone(&self, tone: Option<Ringtone>) -> Result<()> {
        register_current_thread();
        let mut cur = self.ring.lock().unwrap();
        if cur.as_ref().map(|r| r.tone) == tone {
            return Ok(());
        }
        if let Some(old) = cur.take() {
            // SAFETY: `old` foi criado por `RingPort::start` e ainda não foi destruído.
            unsafe { old.stop() };
        }
        if let Some(t) = tone {
            // SAFETY: o pjsua está iniciado (existe um Endpoint).
            *cur = Some(unsafe { RingPort::start(t, self.ring_device, self.ring_volume())? });
        }
        Ok(())
    }

    /// Volume do toque: 1.0 = volume original, de 0.0 a [`MAX_RING_VOLUME`]. Se o toque está
    /// tocando, recomeça já com o volume novo (para ouvir a diferença na hora).
    pub fn set_ringtone_volume(&self, volume: f32) -> Result<()> {
        register_current_thread();
        let volume = volume.clamp(0.0, MAX_RING_VOLUME);
        self.ring_volume.store(volume.to_bits(), Ordering::Relaxed);
        let mut cur = self.ring.lock().unwrap();
        if let Some(old) = cur.take() {
            let tone = old.tone;
            // SAFETY: `old` foi criado por `RingPort::start` e ainda não foi destruído; o pjsua
            // está iniciado (existe um Endpoint).
            unsafe {
                old.stop();
                *cur = Some(RingPort::start(tone, self.ring_device, volume)?);
            }
        }
        Ok(())
    }

    fn ring_volume(&self) -> f32 {
        f32::from_bits(self.ring_volume.load(Ordering::Relaxed))
    }

    /// Começa a medir o nível do microfone (`None` = padrão do sistema), sem chamada. A medição
    /// abre o dispositivo escolhido por conta própria, então serve para testar uma escolha
    /// antes de salvá-la. Trocar de dispositivo reinicia a medição.
    pub fn start_mic_monitor(&self, device: Option<&str>) -> Result<()> {
        register_current_thread();
        let id = match device {
            // SAFETY: o pjsua está iniciado (existe um Endpoint).
            Some(spec) => unsafe { resolve_device(&enum_audio_devices()?, spec, true)? },
            // SAFETY: idem.
            None => unsafe { system_default_device(&enum_audio_devices()?, true).unwrap_or(-1) },
        };
        let mut cur = self.mic.lock().unwrap();
        if let Some(old) = cur.take() {
            // SAFETY: criado por `MicMonitor::start`, ainda não destruído.
            unsafe { old.stop() };
        }
        // SAFETY: idem.
        *cur = Some(unsafe { MicMonitor::start(id)? });
        Ok(())
    }

    pub fn stop_mic_monitor(&self) {
        register_current_thread();
        if let Some(m) = self.mic.lock().unwrap().take() {
            // SAFETY: criado por `MicMonitor::start`, ainda não destruído.
            unsafe { m.stop() };
        }
    }

    /// Níveis de áudio da conversa, de 0.0 a 1.0: `(microfone, fone)`. O microfone já vem com
    /// o ganho e o mudo aplicados; o fone, com o volume. Só têm sinal com o som aberto
    /// (durante uma chamada).
    pub fn call_levels(&self) -> (f32, f32) {
        register_current_thread();
        let (mut tx, mut rx) = (0u32, 0u32);
        // SAFETY: slot 0 é sempre o dispositivo de som; os ponteiros são locais.
        let r = unsafe { sys::pjsua_conf_get_signal_level(0, &mut tx, &mut rx) };
        if r != 0 {
            return (0.0, 0.0);
        }
        // Escala 0-255 do bridge (tipo μ-law). `rx` vem do microfone e `tx` vai ao fone.
        (rx as f32 / 255.0, tx as f32 / 255.0)
    }

    /// Nível do microfone (0.0 a 1.0) desde a última leitura; 0.0 sem medição.
    pub fn mic_level(&self) -> f32 {
        match self.mic.lock().unwrap().as_ref() {
            Some(m) => peak_to_level(m.peak().swap(0, Ordering::Relaxed) as f32 * self.mic_gain()),
            None => 0.0,
        }
    }

    /// Silencia/reativa o microfone (afeta todas as chamadas).
    pub fn set_mic_muted(&self, muted: bool) -> Result<()> {
        self.mic_muted.store(muted, Ordering::Relaxed);
        self.apply_mic_level()
    }

    /// Ganho do microfone: 1.0 = sem alteração, até 2.0 (+6 dB). Vale para as chamadas e
    /// para o medidor de nível.
    pub fn set_mic_gain(&self, gain: f32) -> Result<()> {
        self.mic_gain
            .store(gain.clamp(0.0, MAX_MIC_GAIN).to_bits(), Ordering::Relaxed);
        self.apply_mic_level()
    }

    /// Volume do fone/alto-falante: 1.0 = sem alteração, até 2.0 (+6 dB). Vale para as
    /// chamadas (e para o toque, quando ele sai pelo mesmo dispositivo da chamada).
    pub fn set_speaker_volume(&self, volume: f32) -> Result<()> {
        register_current_thread();
        // SAFETY: o slot 0 é sempre o dispositivo de som do conference bridge.
        check(
            unsafe { sys::pjsua_conf_adjust_tx_level(0, volume.clamp(0.0, MAX_MIC_GAIN)) },
            "volume do fone",
        )
    }

    fn mic_gain(&self) -> f32 {
        f32::from_bits(self.mic_gain.load(Ordering::Relaxed))
    }

    fn apply_mic_level(&self) -> Result<()> {
        register_current_thread();
        let level = if self.mic_muted.load(Ordering::Relaxed) {
            0.0
        } else {
            self.mic_gain()
        };
        // SAFETY: o slot 0 é sempre o dispositivo de som do conference bridge.
        check(
            unsafe { sys::pjsua_conf_adjust_rx_level(0, level) },
            "ganho do microfone",
        )
    }

    pub fn call_stats(&self, call_id: CallId) -> Option<CallStats> {
        register_current_thread();
        // SAFETY: struct zerada é um valor válido para a função preencher.
        unsafe {
            let mut st: sys::pjsua_stream_stat = std::mem::zeroed();
            if sys::pjsua_call_get_stream_stat(call_id, 0, &mut st) != 0 {
                return None;
            }
            let mut si: sys::pjsua_stream_info = std::mem::zeroed();
            let codec = (sys::pjsua_call_get_stream_info(call_id, 0, &mut si) == 0
                && si.type_ == sys::pjmedia_type_PJMEDIA_TYPE_AUDIO)
                .then(|| {
                    let f = &si.info.aud.fmt;
                    format!("{}/{}", from_pj(&f.encoding_name), f.clock_rate)
                });
            Some(CallStats {
                rx_packets: st.rtcp.rx.pkt,
                tx_packets: st.rtcp.tx.pkt,
                rx_lost: st.rtcp.rx.loss as i32,
                tx_lost: st.rtcp.tx.loss as i32,
                rtt_ms: (st.rtcp.rtt.n > 0).then(|| st.rtcp.rtt.last as f64 / 1000.0),
                rx_jitter_ms: st.rtcp.rx.jitter.last as f64 / 1000.0,
                tx_jitter_ms: st.rtcp.tx.jitter.last as f64 / 1000.0,
                codec,
                srtp: srtp_suite(call_id),
            })
        }
    }

    pub fn audio_devices(&self) -> Result<Vec<AudioDevice>> {
        register_current_thread();
        // SAFETY: o array tem `count` posições; o pjsua atualiza `count` com o total real.
        unsafe { enum_audio_devices() }
    }

    /// Define os dispositivos usados em chamadas, sem abrir o áudio imediatamente.
    pub fn set_audio_devices(&self, capture: Option<&str>, playback: Option<&str>) -> Result<()> {
        register_current_thread();
        // SAFETY: ver `apply_audio_devices`.
        unsafe { apply_audio_devices(capture, playback) }
    }
}

impl Drop for Endpoint {
    fn drop(&mut self) {
        register_current_thread();
        if let Some(m) = self.mic.lock().unwrap().take() {
            // SAFETY: o pjsua ainda existe; o medidor precisa sair antes de `pjsua_destroy`.
            unsafe { m.stop() };
        }
        if let Some(r) = self.ring.lock().unwrap().take() {
            // SAFETY: o pjsua ainda existe; o toque precisa sair antes de `pjsua_destroy`.
            unsafe { r.stop() };
        }
        for (_, id) in self.recorders.lock().unwrap().drain() {
            // SAFETY: o pjsua ainda existe; destruir fecha o arquivo WAV corretamente.
            unsafe { sys::pjsua_recorder_destroy(id) };
        }
        // SAFETY: único dono do estado global; nenhuma outra chamada acontece depois.
        unsafe {
            sys::pjsua_destroy();
        }
        *TX.lock().unwrap() = None;
        IN_USE.store(false, Ordering::SeqCst);
    }
}

/// Maior ganho/volume aceito (o bridge do pjsua guarda o nível em 8 bits: 2.0 = +6 dB).
pub const MAX_MIC_GAIN: f32 = 2.0;
/// Volume máximo do toque (2.0 = o dobro do original; o toque normal fica perto do limite do
/// 16 bits nesse ponto).
pub const MAX_RING_VOLUME: f32 = 2.0;

/// Amplitude do gerador de tom (0..32767) para um volume base e um multiplicador. Nunca 0:
/// para o PJSIP, volume 0 quer dizer "volume padrão", não silêncio.
fn tone_amplitude(base: i16, volume: f32) -> i16 {
    (base as f32 * volume).round().clamp(1.0, i16::MAX as f32) as i16
}

/// Toques que o programa sabe tocar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ringtone {
    /// Chamada recebida sem outra em andamento: "ring-ring" bem audível.
    Ring,
    /// Chamada recebida durante uma conversa: dois bipes curtos e baixos.
    Waiting,
}

/// Porta geradora de tom ligada ao dispositivo de som (slot 0 do conference bridge).
struct RingPort {
    tone: Ringtone,
    pool: *mut sys::pj_pool_t,
    port: *mut sys::pjmedia_port,
    slot: sys::pjsua_conf_port_id,
    /// Saída de som própria do toque (nula quando o toque vai pelo bridge, no dispositivo da chamada).
    snd: *mut sys::pjmedia_snd_port,
}

// SAFETY: os ponteiros só são usados sob o `Mutex` do Endpoint, e a API do pjsua é thread-safe.
unsafe impl Send for RingPort {}

impl RingPort {
    unsafe fn start(tone: Ringtone, device: Option<i32>, volume: f32) -> Result<RingPort> {
        // (freq1, freq2, ligado ms, desligado ms, volume 0..32767)
        let pattern: &[(i16, i16, i16, i16, i16)] = match tone {
            Ringtone::Ring => &[(440, 480, 400, 200, 14000), (440, 480, 400, 2000, 14000)],
            Ringtone::Waiting => &[(440, 0, 150, 150, 6000), (440, 0, 150, 3500, 6000)],
        };
        let pool = sys::pjsua_pool_create(c"ringtone".as_ptr(), 1024, 1024);
        if pool.is_null() {
            return Err(Error::msg("toque", "sem memória"));
        }
        let mut port: *mut sys::pjmedia_port = ptr::null_mut();
        let mut r = sys::pjmedia_tonegen_create(pool, 16000, 1, 320, 16, 0, &mut port);
        if r == 0 {
            let mut descs: Vec<sys::pjmedia_tone_desc> = pattern
                .iter()
                .map(|&(f1, f2, on, off, vol)| {
                    let mut d: sys::pjmedia_tone_desc = std::mem::zeroed();
                    d.freq1 = f1;
                    d.freq2 = f2;
                    d.on_msec = on;
                    d.off_msec = off;
                    d.volume = tone_amplitude(vol, volume);
                    d
                })
                .collect();
            r = sys::pjmedia_tonegen_play(
                port,
                descs.len() as _,
                descs.as_mut_ptr(),
                sys::PJMEDIA_TONEGEN_LOOP as _,
            );
        }
        let mut slot: sys::pjsua_conf_port_id = -1;
        let mut snd: *mut sys::pjmedia_snd_port = ptr::null_mut();
        if r == 0 {
            match device {
                // Dispositivo próprio: o gerador de tom toca direto, fora do bridge da chamada.
                Some(dev) => {
                    r = sys::pjmedia_snd_port_create_player(
                        pool, dev, 16000, 1, 320, 16, 0, &mut snd,
                    );
                    if r == 0 {
                        r = sys::pjmedia_snd_port_connect(snd, port);
                    }
                }
                None => {
                    r = sys::pjsua_conf_add_port(pool, port, &mut slot);
                    if r == 0 {
                        r = sys::pjsua_conf_connect(slot, 0);
                    }
                }
            }
        }
        let rp = RingPort {
            tone,
            pool,
            port,
            slot,
            snd,
        };
        if r != 0 {
            rp.stop();
            return check(r, "toque de chamada").map(|_| unreachable!());
        }
        Ok(rp)
    }

    unsafe fn stop(self) {
        if !self.snd.is_null() {
            sys::pjmedia_snd_port_destroy(self.snd);
        }
        if self.slot >= 0 {
            sys::pjsua_conf_remove_port(self.slot);
        }
        if !self.port.is_null() {
            sys::pjmedia_port_destroy(self.port);
        }
        sys::pj_pool_release(self.pool);
    }
}

/// Pico de amplitude (0..32768) → 0.0..1.0 numa escala em dB (-60 dB a 0 dB).
fn peak_to_level(peak: f32) -> f32 {
    if peak <= 0.0 {
        return 0.0;
    }
    let db = 20.0 * (peak / 32768.0).log10();
    ((db + 60.0) / 60.0).clamp(0.0, 1.0)
}

/// Medidor de nível: um `pjmedia_snd_port` de captura ligado a uma porta nossa que só
/// guarda o maior valor visto.
struct MicMonitor {
    pool: *mut sys::pj_pool_t,
    snd: *mut sys::pjmedia_snd_port,
    port: *mut sys::pjmedia_port,
}

// SAFETY: só é usado sob o `Mutex` do Endpoint; o pico é atômico.
unsafe impl Send for MicMonitor {}

unsafe extern "C" fn mic_put_frame(
    port: *mut sys::pjmedia_port,
    frame: *mut sys::pjmedia_frame,
) -> sys::pj_status_t {
    let f = &*frame;
    if f.buf.is_null() || f.type_ != sys::pjmedia_frame_type_PJMEDIA_FRAME_TYPE_AUDIO {
        return 0;
    }
    let peak = &*((*port).port_data.pdata as *const std::sync::atomic::AtomicU32);
    let samples = std::slice::from_raw_parts(f.buf as *const i16, f.size / 2);
    let max = samples
        .iter()
        .map(|s| s.unsigned_abs() as u32)
        .max()
        .unwrap_or(0);
    peak.fetch_max(max, Ordering::Relaxed);
    0
}

impl MicMonitor {
    const RATE: u32 = 16000;
    const FRAME: u32 = 320; // 20 ms

    fn peak(&self) -> &std::sync::atomic::AtomicU32 {
        // SAFETY: `pdata` aponta para o AtomicU32 criado em `start`, vivo até `stop`.
        unsafe { &*((*self.port).port_data.pdata as *const std::sync::atomic::AtomicU32) }
    }

    unsafe fn start(device: i32) -> Result<MicMonitor> {
        let pool = sys::pjsua_pool_create(c"micmon".as_ptr(), 1024, 1024);
        if pool.is_null() {
            return Err(Error::msg("microfone", "sem memória"));
        }
        let port = sys::pj_pool_alloc(pool, std::mem::size_of::<sys::pjmedia_port>())
            as *mut sys::pjmedia_port;
        ptr::write_bytes(port, 0, 1);
        let name = to_pj("micmon");
        // 'M' 'L' 'V' 'L': assinatura qualquer, só precisa ser única entre as portas.
        let sig = u32::from_be_bytes(*b"MLVL");
        let mut r = sys::pjmedia_port_info_init(
            &mut (*port).info,
            &name,
            sig,
            Self::RATE,
            1,
            16,
            Self::FRAME,
        );
        let mut snd: *mut sys::pjmedia_snd_port = ptr::null_mut();
        if r == 0 {
            let peak = Box::into_raw(Box::new(std::sync::atomic::AtomicU32::new(0)));
            (*port).port_data.pdata = peak as *mut _;
            (*port).put_frame = Some(mic_put_frame);
            r = sys::pjmedia_snd_port_create_rec(
                pool,
                device,
                Self::RATE,
                1,
                Self::FRAME,
                16,
                0,
                &mut snd,
            );
            if r == 0 {
                r = sys::pjmedia_snd_port_connect(snd, port);
            }
        }
        let m = MicMonitor { pool, snd, port };
        if r != 0 {
            m.stop();
            return check(r, "teste do microfone").map(|_| unreachable!());
        }
        Ok(m)
    }

    unsafe fn stop(self) {
        if !self.snd.is_null() {
            sys::pjmedia_snd_port_destroy(self.snd);
        }
        let pdata = (*self.port).port_data.pdata as *mut std::sync::atomic::AtomicU32;
        if !pdata.is_null() {
            drop(Box::from_raw(pdata));
        }
        sys::pj_pool_release(self.pool);
    }
}

fn valid_dtmf(digits: &str) -> bool {
    !digits.is_empty()
        && digits
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, '*' | '#' | 'A'..='D' | 'a'..='d'))
}

/// Cifra do SRTP se (e só se) o SRTP estiver **ativo** na mídia da chamada.
fn srtp_suite(call_id: CallId) -> Option<String> {
    // SAFETY: struct zerada é válida para a função preencher; `buffer` guarda um
    // `pjmedia_srtp_info` (por isso a leitura desalinhada) e `cbsize` diz o tamanho real.
    unsafe {
        let mut ti: sys::pjmedia_transport_info = std::mem::zeroed();
        if sys::pjsua_call_get_med_transport_info(call_id, 0, &mut ti) != 0 {
            return None;
        }
        let n = (ti.specific_info_cnt as usize).min(ti.spc_info.len());
        ti.spc_info[..n]
            .iter()
            .find(|i| {
                i.type_ == sys::pjmedia_transport_type_PJMEDIA_TRANSPORT_TYPE_SRTP
                    && i.cbsize as usize >= std::mem::size_of::<sys::pjmedia_srtp_info>()
            })
            .and_then(|i| {
                let info =
                    std::ptr::read_unaligned(i.buffer.as_ptr() as *const sys::pjmedia_srtp_info);
                (info.active != 0).then(|| from_pj(&info.tx_policy.name))
            })
    }
}

unsafe fn enum_audio_devices() -> Result<Vec<AudioDevice>> {
    let mut infos: Vec<sys::pjmedia_aud_dev_info> = (0..64).map(|_| std::mem::zeroed()).collect();
    let mut count: u32 = infos.len() as u32;
    check(
        sys::pjsua_enum_aud_devs(infos.as_mut_ptr(), &mut count),
        "listar dispositivos de áudio",
    )?;
    let cstr = |a: &[c_char]| {
        std::ffi::CStr::from_ptr(a.as_ptr())
            .to_string_lossy()
            .into_owned()
    };
    let nodes = PW_NODES.lock().unwrap();
    Ok(infos[..count as usize]
        .iter()
        .map(|i| {
            let mut d = AudioDevice {
                id: i.id,
                name: cstr(&i.name),
                description: None,
                driver: cstr(&i.driver),
                inputs: i.input_count,
                outputs: i.output_count,
            };
            // O ALSA abre uma saída do PipeWire também para captura (grava o que ela toca):
            // vale o tipo que o PipeWire informa.
            if let Some(n) = nodes.iter().find(|n| n.alsa_name() == d.name) {
                d.description = Some(n.description.clone());
                if n.output {
                    d.inputs = 0;
                } else {
                    d.outputs = 0;
                }
            }
            d
        })
        .collect())
}

/// Acrescenta os aparelhos do PipeWire à lista de dispositivos ALSA do PJSIP. Os dispositivos
/// de sempre vêm primeiro e na mesma ordem: o "padrão do sistema" (primeiro da lista) não muda.
unsafe fn register_pipewire_nodes() -> Result<()> {
    let nodes = pipewire::nodes();
    if nodes.is_empty() {
        PW_NODES.lock().unwrap().clear();
        return Ok(());
    }
    let max = sys::PJMEDIA_AUD_DEV_MAX_DEVS as usize;
    let mut names: Vec<String> = enum_audio_devices()?
        .into_iter()
        .map(|d| d.name)
        .filter(|n| !n.starts_with(pipewire::NODE_PREFIX))
        .collect();
    names.truncate(max.saturating_sub(nodes.len()));
    names.extend(nodes.iter().map(|n| n.alsa_name()));
    names.truncate(max);
    let cnames: Vec<CString> = names
        .iter()
        .filter_map(|n| CString::new(n.as_str()).ok())
        .collect();
    let mut ptrs: Vec<*const c_char> = cnames.iter().map(|c| c.as_ptr()).collect();
    *PW_NODES.lock().unwrap() = nodes;
    // SAFETY: `ptrs` aponta para `cnames`, vivos durante a chamada; o PJSIP copia os nomes.
    check(
        sys::pjmedia_aud_alsa_set_devices(ptr::null_mut(), ptrs.len() as _, ptrs.as_mut_ptr()),
        "registrar aparelhos do PipeWire",
    )
}

/// Escolhe um dispositivo por id numérico, nome exato ou trecho do nome.
fn resolve_device(devs: &[AudioDevice], spec: &str, input: bool) -> Result<i32> {
    let usable = |d: &&AudioDevice| if input { d.inputs > 0 } else { d.outputs > 0 };
    let kind = if input { "captura" } else { "reprodução" };
    if let Ok(id) = spec.parse::<i32>() {
        return devs
            .iter()
            .filter(usable)
            .find(|d| d.id == id)
            .map(|d| d.id)
            .ok_or_else(|| Error::msg("áudio", format!("dispositivo de {kind} {id} não existe")));
    }
    if let Some(d) = devs.iter().filter(usable).find(|d| d.name == spec) {
        return Ok(d.id);
    }
    let needle = spec.to_lowercase();
    let matches: Vec<_> = devs
        .iter()
        .filter(usable)
        .filter(|d| d.name.to_lowercase().contains(&needle))
        .collect();
    match matches.as_slice() {
        [d] => Ok(d.id),
        [] => Err(Error::msg(
            "áudio",
            format!("nenhum dispositivo de {kind} corresponde a \"{spec}\""),
        )),
        many => Err(Error::msg(
            "áudio",
            format!(
                "\"{spec}\" é ambíguo para {kind}: {}",
                many.iter()
                    .map(|d| d.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )),
    }
}

unsafe fn apply_audio_devices(capture: Option<&str>, playback: Option<&str>) -> Result<()> {
    let devs = enum_audio_devices()?;
    let mut prm: sys::pjsua_snd_dev_param = std::mem::zeroed();
    sys::pjsua_snd_dev_param_default(&mut prm);
    // Um aparelho do PipeWire escolhido pode estar desconectado (fone USB): aí vale o padrão
    // do sistema, em vez de o programa não iniciar.
    let pick = |spec: Option<&str>, input: bool| match spec {
        None => Ok(system_default_device(&devs, input)),
        Some(spec) => match resolve_device(&devs, spec, input) {
            Err(_) if spec.starts_with(pipewire::NODE_PREFIX) => {
                Ok(system_default_device(&devs, input))
            }
            r => r.map(Some),
        },
    };
    if let Some(id) = pick(capture, true)? {
        prm.capture_dev = id;
    }
    if let Some(id) = pick(playback, false)? {
        prm.playback_dev = id;
    }
    prm.mode = sys::pjsua_snd_dev_mode_PJSUA_SND_DEV_NO_IMMEDIATE_OPEN;
    check(
        sys::pjsua_set_snd_dev2(&prm),
        "definir dispositivos de áudio",
    )
}

/// O "padrão do sistema" de verdade: o dispositivo ALSA `default` (com PipeWire ou PulseAudio,
/// o servidor de som). O padrão do PJSIP é só o primeiro da lista, que pode ser um plugin que
/// abre o hardware direto (ex.: `lavrate`, que vai para `plug:hw`) e briga com o PipeWire.
/// `None`: nenhum desses existe; fica o padrão do PJSIP.
fn system_default_device(devs: &[AudioDevice], input: bool) -> Option<i32> {
    ["default", "pipewire", "pulse"].iter().find_map(|name| {
        devs.iter()
            .find(|d| d.name == *name && if input { d.inputs > 0 } else { d.outputs > 0 })
            .map(|d| d.id)
    })
}

unsafe fn apply_codecs(codecs: &[String]) -> Result<()> {
    if codecs.is_empty() {
        return Ok(());
    }
    let mut infos: Vec<sys::pjsua_codec_info> = (0..64).map(|_| std::mem::zeroed()).collect();
    let mut count: u32 = infos.len() as u32;
    check(
        sys::pjsua_enum_codecs(infos.as_mut_ptr(), &mut count),
        "listar codecs",
    )?;
    for i in &infos[..count as usize] {
        sys::pjsua_codec_set_priority(&i.codec_id, 0);
    }
    for (n, name) in codecs.iter().enumerate() {
        let id = to_pj(name);
        let prio = 255u32.saturating_sub(n as u32).max(1) as u8;
        check(
            sys::pjsua_codec_set_priority(&id, prio),
            &format!("codec \"{name}\""),
        )?;
    }
    Ok(())
}

unsafe fn init(cfg: &EndpointConfig) -> Result<sys::pjsua_transport_id> {
    // Antes do create: senão os logs de inicialização (nível 4) vazam mesmo com log_level baixo.
    sys::pj_log_set_level(cfg.log_level as _);
    check(sys::pjsua_create(), "pjsua_create")?;
    let r = init_inner(cfg);
    if r.is_err() {
        sys::pjsua_destroy();
    }
    r
}

unsafe fn init_inner(cfg: &EndpointConfig) -> Result<sys::pjsua_transport_id> {
    let mut ua: sys::pjsua_config = std::mem::zeroed();
    sys::pjsua_config_default(&mut ua);
    ua.max_calls = 4;
    // A string precisa viver até `pjsua_init` (o pjsua copia lá dentro).
    let stun = cfg.stun_server.as_deref().filter(|s| !s.trim().is_empty());
    if let Some(stun) = stun {
        ua.stun_srv_cnt = 1;
        ua.stun_srv[0] = to_pj(stun);
        // Um STUN fora do ar não pode impedir o softphone de funcionar.
        ua.stun_ignore_failure = 1;
    }
    let user_agent = cfg.user_agent.clone();
    ua.user_agent = to_pj(&user_agent);
    ua.cb.on_reg_state2 = Some(on_reg_state2);
    ua.cb.on_incoming_call = Some(on_incoming_call);
    ua.cb.on_call_state = Some(on_call_state);
    ua.cb.on_call_media_state = Some(on_call_media_state);
    ua.cb.on_call_transfer_status = Some(on_call_transfer_status);
    ua.cb.on_dtmf_digit2 = Some(on_dtmf_digit2);
    ua.cb.on_buddy_dlg_event_state = Some(on_buddy_dlg_event_state);
    ua.cb.on_mwi_info = Some(on_mwi_info);

    let mut log: sys::pjsua_logging_config = std::mem::zeroed();
    sys::pjsua_logging_config_default(&mut log);
    log.level = cfg.log_level;
    log.console_level = cfg.log_level;
    log.msg_logging = (cfg.log_level >= 5) as _;

    let mut media: sys::pjsua_media_config = std::mem::zeroed();
    sys::pjsua_media_config_default(&mut media);
    media.no_vad = cfg.no_vad as _;
    media.enable_ice = cfg.ice as _;
    media.ec_options = cfg.echo.options();
    if let Some(tail) = cfg.echo_tail_ms {
        media.ec_tail_len = tail;
    }

    check(sys::pjsua_init(&ua, &log, &media), "pjsua_init")?;
    // Sem PipeWire (ou com falha), seguem só os dispositivos ALSA de sempre.
    let _ = register_pipewire_nodes();

    let mut tcfg: sys::pjsua_transport_config = std::mem::zeroed();
    sys::pjsua_transport_config_default(&mut tcfg);
    tcfg.port = cfg.local_port as _;
    // As strings precisam viver até depois de `pjsua_transport_create` (o PJSIP copia lá dentro).
    let ca_file = pick_ca_file(cfg.tls_ca_file.as_deref(), |p| {
        std::path::Path::new(p).is_file()
    });
    if cfg.transport == Transport::Tls {
        tcfg.tls_setting.verify_server = cfg.tls_verify as _;
        if let Some(ca) = &ca_file {
            tcfg.tls_setting.ca_list_file = to_pj(ca);
        }
    }
    let mut tid: sys::pjsua_transport_id = -1;
    check(
        sys::pjsua_transport_create(cfg.transport.raw(), &tcfg, &mut tid),
        "criar transporte",
    )?;

    check(sys::pjsua_start(), "pjsua_start")?;

    apply_codecs(&cfg.codecs)?;
    if cfg.null_audio {
        check(sys::pjsua_set_null_snd_dev(), "áudio nulo")?;
    } else {
        apply_audio_devices(
            cfg.capture_device.as_deref(),
            cfg.playback_device.as_deref(),
        )?;
    }
    Ok(tid)
}

// ---------------------------------------------------------------------------
// Callbacks (rodam em threads do PJSIP: só enviam eventos, nunca bloqueiam).
// ---------------------------------------------------------------------------

unsafe extern "C" fn on_reg_state2(acc_id: sys::pjsua_acc_id, info: *mut sys::pjsua_reg_info) {
    if info.is_null() || (*info).cbparam.is_null() {
        return;
    }
    let cb = &*(*info).cbparam;
    let ok = cb.status == 0 && (200..300).contains(&cb.code);
    emit(Event::Registration {
        acc_id,
        code: cb.code as u16,
        reason: from_pj(&cb.reason),
        registered: ok && cb.is_unreg == 0 && cb.expiration > 0,
    });
}

unsafe fn call_info(call_id: sys::pjsua_call_id) -> Option<sys::pjsua_call_info> {
    let mut ci: sys::pjsua_call_info = std::mem::zeroed();
    (sys::pjsua_call_get_info(call_id, &mut ci) == 0).then_some(ci)
}

fn call_info_safe(call_id: CallId) -> Option<sys::pjsua_call_info> {
    // SAFETY: o pjsua valida o id da chamada.
    unsafe { call_info(call_id) }
}

/// Liga o microfone (slot 0) e a chamada ao gravador enquanto há conversa; senão desliga os dois.
unsafe fn connect_recorder(call_id: CallId, recorder: sys::pjsua_recorder_id) {
    let sink = sys::pjsua_recorder_get_conf_port(recorder);
    if sink < 0 {
        return;
    }
    let talking = call_info(call_id).filter(|ci| {
        ci.conf_slot >= 0
            && matches!(
                MediaStatus::from_raw(ci.media_status),
                MediaStatus::Active | MediaStatus::RemoteHold
            )
    });
    match talking {
        Some(ci) => {
            sys::pjsua_conf_connect(0, sink);
            sys::pjsua_conf_connect(ci.conf_slot, sink);
        }
        None => {
            sys::pjsua_conf_disconnect(0, sink);
        }
    }
}

unsafe extern "C" fn on_incoming_call(
    acc_id: sys::pjsua_acc_id,
    call_id: sys::pjsua_call_id,
    _rdata: *mut sys::pjsip_rx_data,
) {
    // 180 Ringing: o chamador passa a ouvir o toque.
    sys::pjsua_call_answer(call_id, 180, ptr::null(), ptr::null());
    if let Some(ci) = call_info(call_id) {
        emit(Event::IncomingCall {
            call_id,
            acc_id,
            from: from_pj(&ci.remote_info),
        });
    }
}

unsafe extern "C" fn on_call_state(call_id: sys::pjsua_call_id, _e: *mut sys::pjsip_event) {
    if let Some(ci) = call_info(call_id) {
        emit(Event::CallState {
            call_id,
            state: CallState::from_raw(ci.state),
            status_code: ci.last_status as u16,
            reason: from_pj(&ci.last_status_text),
        });
    }
}

unsafe extern "C" fn on_call_media_state(call_id: sys::pjsua_call_id) {
    let Some(ci) = call_info(call_id) else { return };
    let status = MediaStatus::from_raw(ci.media_status);
    if status == MediaStatus::Active && ci.conf_slot >= 0 {
        // Liga a chamada ao dispositivo de som (slot 0) nos dois sentidos.
        sys::pjsua_conf_connect(ci.conf_slot, 0);
        sys::pjsua_conf_connect(0, ci.conf_slot);
    }
    emit(Event::MediaState { call_id, status });
}

unsafe extern "C" fn on_call_transfer_status(
    call_id: sys::pjsua_call_id,
    st_code: std::ffi::c_int,
    st_text: *const sys::pj_str_t,
    final_: sys::pj_bool_t,
    _p_cont: *mut sys::pj_bool_t,
) {
    emit(Event::TransferStatus {
        call_id,
        code: st_code as u16,
        text: if st_text.is_null() {
            String::new()
        } else {
            from_pj(&*st_text)
        },
        finished: final_ != 0,
    });
}

unsafe extern "C" fn on_dtmf_digit2(
    call_id: sys::pjsua_call_id,
    info: *const sys::pjsua_dtmf_info,
) {
    if info.is_null() {
        return;
    }
    if let Some(digit) = char::from_u32((*info).digit) {
        emit(Event::Dtmf { call_id, digit });
    }
}

/// Estado do diálogo (dialog-info, RFC 4235) → estado do ramal.
fn dialog_to_state(dialog_state: &str, direction: &str) -> BuddyState {
    match dialog_state.to_ascii_lowercase().as_str() {
        "confirmed" => BuddyState::Busy,
        // Chamada entrando no ramal = tocando; ele chamando alguém = ocupado.
        "trying" | "proceeding" | "early" => {
            if direction.eq_ignore_ascii_case("initiator") {
                BuddyState::Busy
            } else {
                BuddyState::Ringing
            }
        }
        // vazio (sem diálogo) ou terminado
        _ => BuddyState::Idle,
    }
}

unsafe extern "C" fn on_buddy_dlg_event_state(buddy_id: sys::pjsua_buddy_id) {
    let mut info: sys::pjsua_buddy_dlg_event_info = std::mem::zeroed();
    if sys::pjsua_buddy_get_dlg_event_info(buddy_id, &mut info) != 0 {
        return;
    }
    if info.sub_state != sys::pjsip_evsub_state_PJSIP_EVSUB_STATE_ACTIVE {
        return;
    }
    let st = dialog_to_state(
        &from_pj(&info.dialog_state),
        &from_pj(&info.dialog_direction),
    );
    emit(Event::Buddy {
        buddy_id,
        uri: from_pj(&info.uri),
        state: st,
    });
}

unsafe extern "C" fn on_mwi_info(acc_id: sys::pjsua_acc_id, info: *mut sys::pjsua_mwi_info) {
    if info.is_null() || (*info).rdata.is_null() {
        return;
    }
    let msg = (*(*info).rdata).msg_info.msg;
    if msg.is_null() || (*msg).body.is_null() {
        return;
    }
    let body = &*(*msg).body;
    if body.data.is_null() || body.len == 0 {
        return;
    }
    let bytes = std::slice::from_raw_parts(body.data as *const u8, body.len as usize);
    emit(Event::Mwi {
        acc_id,
        summary: parse_message_summary(&String::from_utf8_lossy(bytes)),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_amplitude_scales_and_never_hits_zero() {
        assert_eq!(tone_amplitude(14000, 1.0), 14000);
        assert_eq!(tone_amplitude(14000, 0.5), 7000);
        assert_eq!(tone_amplitude(14000, 2.0), 28000);
        assert_eq!(tone_amplitude(30000, 2.0), i16::MAX);
        assert_eq!(tone_amplitude(14000, 0.0), 1); // 0 seria "volume padrão" no PJSIP
    }

    #[test]
    fn dialog_states() {
        assert_eq!(dialog_to_state("", ""), BuddyState::Idle);
        assert_eq!(dialog_to_state("terminated", ""), BuddyState::Idle);
        assert_eq!(dialog_to_state("confirmed", "recipient"), BuddyState::Busy);
        assert_eq!(dialog_to_state("early", "recipient"), BuddyState::Ringing);
        assert_eq!(dialog_to_state("early", "initiator"), BuddyState::Busy);
    }

    fn dev(id: i32, name: &str, inputs: u32, outputs: u32) -> AudioDevice {
        AudioDevice {
            id,
            name: name.into(),
            description: None,
            driver: "ALSA".into(),
            inputs,
            outputs,
        }
    }

    #[test]
    fn system_default_is_the_alsa_default_not_the_first_device() {
        let devs = [
            dev(0, "lavrate", 1, 1), // plugin que vai direto ao hardware
            dev(1, "pipewire", 1, 1),
            dev(2, "default", 1, 1),
        ];
        assert_eq!(system_default_device(&devs, true), Some(2));
        assert_eq!(system_default_device(&devs, false), Some(2));
        let no_default = [dev(0, "lavrate", 1, 1), dev(1, "pipewire", 0, 1)];
        assert_eq!(system_default_device(&no_default, false), Some(1));
        assert_eq!(system_default_device(&no_default, true), None);
    }

    #[test]
    fn account_uris() {
        let mut a = AccountConfig::new("1001", "x", "pbx.exemplo.com:5060");
        assert_eq!(a.id_uri(), "<sip:1001@pbx.exemplo.com:5060>");
        assert_eq!(a.reg_uri(), "sip:pbx.exemplo.com:5060");
        a.display_name = Some("Maria \"M\"".into());
        a.transport = Transport::Tcp;
        assert_eq!(a.id_uri(), "\"Maria M\" <sip:1001@pbx.exemplo.com:5060>");
        assert_eq!(a.reg_uri(), "sip:pbx.exemplo.com:5060;transport=tcp");
        a.transport = Transport::Tls;
        assert_eq!(a.reg_uri(), "sip:pbx.exemplo.com:5060;transport=tls");
    }

    #[test]
    fn ca_file_choice() {
        let none = |_: &str| false;
        let only = |want: &'static str| move |p: &str| p == want;
        // o arquivo do usuário vence, mesmo que exista um pacote do sistema
        assert_eq!(
            pick_ca_file(Some(" /srv/ca.pem "), only(SYSTEM_CA_BUNDLES[0])).as_deref(),
            Some("/srv/ca.pem")
        );
        // vazio ou só espaços = pacote do sistema
        assert_eq!(
            pick_ca_file(Some("  "), only(SYSTEM_CA_BUNDLES[1])).as_deref(),
            Some(SYSTEM_CA_BUNDLES[1])
        );
        assert_eq!(
            pick_ca_file(None, only(SYSTEM_CA_BUNDLES[0])).as_deref(),
            Some(SYSTEM_CA_BUNDLES[0])
        );
        assert_eq!(pick_ca_file(None, none), None);
    }

    #[test]
    fn device_resolution() {
        let devs = vec![
            dev(0, "default", 1, 1),
            dev(1, "pulse", 1, 1),
            dev(2, "plughw:CARD=USB,DEV=0", 1, 1),
            dev(3, "hdmi:CARD=PCH,DEV=0", 0, 2),
        ];
        assert_eq!(resolve_device(&devs, "pulse", true).unwrap(), 1);
        assert_eq!(resolve_device(&devs, "2", true).unwrap(), 2);
        assert_eq!(resolve_device(&devs, "usb", true).unwrap(), 2);
        // hdmi só tem saída
        assert!(resolve_device(&devs, "hdmi", true).is_err());
        assert_eq!(resolve_device(&devs, "hdmi", false).unwrap(), 3);
        // "default" casa exato, mesmo havendo outros nomes parecidos
        assert_eq!(resolve_device(&devs, "default", false).unwrap(), 0);
        // ambíguo
        let err = resolve_device(&devs, "card", false).unwrap_err();
        assert!(err.message.contains("ambíguo"), "{err}");
        assert!(resolve_device(&devs, "99", true).is_err());
    }

    #[test]
    fn echo_options_bits() {
        use sys::*;
        let base = pjmedia_echo_flag_PJMEDIA_ECHO_USE_SW_ECHO;
        let d = EchoConfig::default();
        assert_eq!(d.options(), pjmedia_echo_flag_PJMEDIA_ECHO_SPEEX | base);

        let c = EchoConfig {
            algorithm: EchoAlgorithm::Webrtc3,
            noise_suppression: true,
            aggressiveness: EchoAggressiveness::Default,
            auto_gain: true,
        };
        let o = c.options();
        assert_eq!(o & pjmedia_echo_flag_PJMEDIA_ECHO_ALGO_MASK, 4);
        assert_ne!(o & pjmedia_echo_flag_PJMEDIA_ECHO_USE_NOISE_SUPPRESSOR, 0);
        assert_ne!(o & pjmedia_echo_flag_PJMEDIA_ECHO_USE_GAIN_CONTROLLER, 0);
        assert_ne!(o & base, 0);

        let a = EchoConfig {
            algorithm: EchoAlgorithm::Webrtc,
            aggressiveness: EchoAggressiveness::Aggressive,
            ..Default::default()
        };
        assert_eq!(a.options() & pjmedia_echo_flag_PJMEDIA_ECHO_ALGO_MASK, 3);
        assert_eq!(
            a.options() & pjmedia_echo_flag_PJMEDIA_ECHO_AGGRESSIVENESS_MASK,
            pjmedia_echo_flag_PJMEDIA_ECHO_AGGRESSIVENESS_AGGRESSIVE
        );
        assert_eq!(
            a.options() & pjmedia_echo_flag_PJMEDIA_ECHO_USE_NOISE_SUPPRESSOR,
            0
        );
    }

    #[test]
    fn dtmf_validation() {
        assert!(valid_dtmf("123*#A"));
        assert!(!valid_dtmf(""));
        assert!(!valid_dtmf("12x"));
        assert!(!valid_dtmf("1 2"));
    }
}
