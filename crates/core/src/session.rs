//! Sessão SIP: um endpoint pjsua + uma conta registrada. É a API usada pela CLI e pela GUI.

use crate::config::{Config, ConfigError, EchoAggressiveness, EchoCanceller, Srtp, Transport};
use crate::reconnect::{NetEvent, NetWatch, Reconnect};
use pjsua::{
    AccountConfig, AudioDevice, CallId, CallStats, Endpoint, EndpointConfig, Event, ReconnectCause,
};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Debug)]
pub enum SessionError {
    Config(ConfigError),
    Sip(pjsua::Error),
    /// Não foi possível criar uma thread de apoio (eventos ou reconexão).
    Thread(String),
    /// Não foi possível criar o arquivo (ou a pasta) da gravação.
    Recording(String),
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SessionError::Config(e) => e.fmt(f),
            SessionError::Sip(e) => e.fmt(f),
            SessionError::Thread(e) => write!(f, "não foi possível criar uma thread: {e}"),
            SessionError::Recording(e) => write!(f, "não foi possível criar o arquivo: {e}"),
        }
    }
}

impl std::error::Error for SessionError {}

impl From<ConfigError> for SessionError {
    fn from(e: ConfigError) -> Self {
        SessionError::Config(e)
    }
}

impl From<pjsua::Error> for SessionError {
    fn from(e: pjsua::Error) -> Self {
        SessionError::Sip(e)
    }
}

/// Opções de execução que não fazem parte da configuração do usuário.
#[derive(Debug, Clone, Default)]
pub struct SessionOptions {
    pub log_level: u32,
    /// Sem placa de som (testes).
    pub null_audio: bool,
    /// Sobrescrevem o `config.toml` (úteis para comparar configurações).
    pub echo_canceller: Option<EchoCanceller>,
    pub noise_suppression: Option<bool>,
    /// Registro de eventos em arquivo, gravado pelo `Backend` (`None` = não grava).
    pub event_log: Option<crate::eventlog::EventLogConfig>,
}

/// Converte a seção `[audio]` (com sobrescritas) na configuração de eco do PJSIP.
/// Retorna também o `echo_tail_ms` efetivo (`Some(0)` desliga o cancelador).
pub fn echo_settings(
    audio: &crate::config::AudioSection,
    opts: &SessionOptions,
) -> (pjsua::EchoConfig, Option<u32>) {
    let canceller = opts.echo_canceller.unwrap_or(audio.echo_canceller);
    let algorithm = match canceller {
        // "off" usa tail 0; o algoritmo é irrelevante
        EchoCanceller::Off | EchoCanceller::Speex => pjsua::EchoAlgorithm::Speex,
        EchoCanceller::Webrtc => pjsua::EchoAlgorithm::Webrtc,
        EchoCanceller::Webrtc3 => pjsua::EchoAlgorithm::Webrtc3,
    };
    let aggressiveness = match audio.echo_aggressiveness {
        EchoAggressiveness::Default => pjsua::EchoAggressiveness::Default,
        EchoAggressiveness::Conservative => pjsua::EchoAggressiveness::Conservative,
        EchoAggressiveness::Moderate => pjsua::EchoAggressiveness::Moderate,
        EchoAggressiveness::Aggressive => pjsua::EchoAggressiveness::Aggressive,
    };
    let echo = pjsua::EchoConfig {
        algorithm,
        noise_suppression: opts.noise_suppression.unwrap_or(audio.noise_suppression),
        aggressiveness,
        auto_gain: audio.auto_gain,
    };
    let tail = if canceller == EchoCanceller::Off {
        Some(0)
    } else {
        audio.echo_tail_ms
    };
    (echo, tail)
}

fn map_transport(t: Transport) -> pjsua::Transport {
    match t {
        Transport::Udp => pjsua::Transport::Udp,
        Transport::Tcp => pjsua::Transport::Tcp,
        Transport::Tls => pjsua::Transport::Tls,
    }
}

fn map_srtp(s: Srtp) -> pjsua::Srtp {
    match s {
        Srtp::Off => pjsua::Srtp::Off,
        Srtp::Optional => pjsua::Srtp::Optional,
        Srtp::Required => pjsua::Srtp::Required,
    }
}

pub struct Session {
    // O Drop do endpoint remove a conta e deve ser o último a rodar: o vigia (que também tem
    // um `Arc` dele) é encerrado e esperado em `Session::drop`, antes de os campos caírem.
    endpoint: Arc<Endpoint>,
    acc_id: pjsua::AccountId,
    config: Config,
    stop_watch: Option<Sender<()>>,
    watcher: Option<JoinHandle<()>>,
}

/// Repassa os eventos do PJSIP para quem usa a `Session`, alimentando a política de
/// reconexão: quando um registro falha, avisa que vai tentar de novo e em quanto tempo.
fn forward_events(
    from_pjsua: Receiver<Event>,
    policy: Arc<Mutex<Reconnect>>,
    to_app: Sender<Event>,
) {
    for ev in from_pjsua {
        let notice = match &ev {
            Event::Registration {
                registered, code, ..
            } => policy
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .on_registration(Instant::now(), *registered, *code),
            _ => None,
        };
        if to_app.send(ev).is_err() {
            break;
        }
        if let Some((attempt, in_secs)) = notice {
            let _ = to_app.send(Event::Reconnecting {
                attempt,
                in_secs,
                cause: ReconnectCause::RegistrationLost,
            });
        }
    }
}

/// Sonda de rede chamada a cada segundo pelo vigia: `Some` = o computador acordou ou a rede mudou.
pub type NetCheck = Box<dyn FnMut() -> Option<NetEvent> + Send>;

/// A sonda de verdade (`NetWatch`). Criada só na primeira chamada, já na thread do vigia: ela
/// resolve o nome do servidor pelo DNS, o que não pode atrasar o início da sessão.
fn system_net_check(server: String) -> NetCheck {
    let mut watch: Option<NetWatch> = None;
    Box::new(move || watch.get_or_insert_with(|| NetWatch::new(&server)).check())
}

/// Vigia: a cada segundo procura suspensão/troca de rede e dispara as tentativas agendadas.
fn watch_loop(
    endpoint: Arc<Endpoint>,
    acc_id: pjsua::AccountId,
    mut net_check: NetCheck,
    policy: Arc<Mutex<Reconnect>>,
    to_app: Sender<Event>,
    stop: Receiver<()>,
) {
    loop {
        match stop.recv_timeout(Duration::from_secs(1)) {
            Err(RecvTimeoutError::Timeout) => {}
            _ => return,
        }
        let now = Instant::now();
        let mut p = policy.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(ev) = net_check() {
            if p.trigger(now) {
                let cause = match ev {
                    NetEvent::Resumed => ReconnectCause::Resumed,
                    NetEvent::Changed => ReconnectCause::NetworkChanged,
                };
                let _ = to_app.send(Event::Reconnecting {
                    attempt: 1,
                    in_secs: 0,
                    cause,
                });
            }
        }
        if p.poll(now).is_some() {
            // Não segura o cadeado durante a chamada ao PJSIP.
            drop(p);
            if endpoint.reregister(acc_id).is_err() {
                // Normalmente "Object is busy" (já há um REGISTER em curso): tenta mais tarde.
                let mut p = policy.lock().unwrap_or_else(|e| e.into_inner());
                if let Some((attempt, in_secs)) = p.on_registration(Instant::now(), false, 503) {
                    let _ = to_app.send(Event::Reconnecting {
                        attempt,
                        in_secs,
                        cause: ReconnectCause::RegistrationLost,
                    });
                }
            }
        }
    }
}

impl Session {
    pub fn start(
        config: Config,
        opts: SessionOptions,
    ) -> Result<(Session, Receiver<Event>), SessionError> {
        let net_check = system_net_check(config.account.server.clone());
        Session::start_with_net_check(config, opts, net_check)
    }

    /// Como [`Session::start`], mas com a sonda de rede dada: permite testar a reconexão
    /// (suspensão, troca de IP) com o PJSIP real, sem mexer na rede do computador.
    #[doc(hidden)]
    pub fn start_with_net_check(
        config: Config,
        opts: SessionOptions,
        net_check: NetCheck,
    ) -> Result<(Session, Receiver<Event>), SessionError> {
        let password = crate::secrets::resolve_password_system(&config)?;
        let (echo, echo_tail_ms) = echo_settings(&config.audio, &opts);
        let ep_cfg = EndpointConfig {
            transport: map_transport(config.account.transport),
            tls_verify: config.network.tls_verify,
            tls_ca_file: config.network.tls_ca_file.clone(),
            local_port: config.network.local_port,
            stun_server: config.network.stun_server.clone(),
            ice: config.network.ice,
            codecs: config.codecs.clone(),
            capture_device: config.audio.capture_device.clone(),
            playback_device: config.audio.playback_device.clone(),
            ringtone_device: config.audio.ringtone_device.clone(),
            null_audio: opts.null_audio,
            // Em testes sem áudio real, mantém o RTP fluindo mesmo em silêncio.
            no_vad: opts.null_audio,
            echo_tail_ms,
            echo,
            log_level: opts.log_level,
            ..Default::default()
        };
        let (endpoint, rx) = Endpoint::new(ep_cfg)?;

        let mut acc = AccountConfig::new(
            config.account.username.clone(),
            password,
            config.account.server.clone(),
        );
        acc.display_name = config.account.display_name.clone();
        acc.transport = map_transport(config.account.transport);
        acc.srtp = map_srtp(config.account.srtp);
        acc.keepalive_secs = config.network.keepalive_secs;
        let acc_id = endpoint.add_account(&acc)?;

        let endpoint = Arc::new(endpoint);
        // Cada processo espalha um pouco as suas tentativas (muitos clientes, um servidor).
        let jitter = (std::process::id() % 100) as f64 / 100.0;
        let policy = Arc::new(Mutex::new(Reconnect::new(jitter)));
        let (to_app, events) = channel();
        {
            let (policy, to_app) = (policy.clone(), to_app.clone());
            std::thread::Builder::new()
                .name("alolinux-events".into())
                .spawn(move || forward_events(rx, policy, to_app))
                .map_err(|e| SessionError::Thread(e.to_string()))?;
        }
        let (stop_watch, stop) = channel();
        let watcher = {
            let endpoint = endpoint.clone();
            std::thread::Builder::new()
                .name("alolinux-watch".into())
                .spawn(move || watch_loop(endpoint, acc_id, net_check, policy, to_app, stop))
                .map_err(|e| SessionError::Thread(e.to_string()))?
        };

        endpoint.set_mic_gain(config.audio.mic_gain as f32 / 100.0)?;
        endpoint.set_speaker_volume(config.audio.speaker_volume as f32 / 100.0)?;
        endpoint.set_ringtone_volume(config.audio.ringtone_volume as f32 / 100.0)?;
        Ok((
            Session {
                endpoint,
                acc_id,
                config,
                stop_watch: Some(stop_watch),
                watcher: Some(watcher),
            },
            events,
        ))
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn account_id(&self) -> pjsua::AccountId {
        self.acc_id
    }

    /// Disca para um ramal/número (ou URI SIP completa).
    pub fn call(&self, target: &str) -> Result<CallId, SessionError> {
        let uri = self.config.outgoing_uri(target)?;
        Ok(self.endpoint.make_call(self.acc_id, &uri)?)
    }

    pub fn answer(&self, call_id: CallId) -> Result<(), SessionError> {
        Ok(self.endpoint.answer(call_id, 200)?)
    }

    pub fn reject(&self, call_id: CallId) -> Result<(), SessionError> {
        Ok(self.endpoint.answer(call_id, 603)?)
    }

    /// Responde 486 (ocupado).
    pub fn busy(&self, call_id: CallId) -> Result<(), SessionError> {
        Ok(self.endpoint.answer(call_id, 486)?)
    }

    pub fn hangup(&self, call_id: CallId) -> Result<(), SessionError> {
        Ok(self.endpoint.hangup(call_id)?)
    }

    pub fn hold(&self, call_id: CallId) -> Result<(), SessionError> {
        Ok(self.endpoint.hold(call_id)?)
    }

    pub fn resume(&self, call_id: CallId) -> Result<(), SessionError> {
        Ok(self.endpoint.resume(call_id)?)
    }

    /// Transferência cega para um ramal/número (ou URI SIP completa).
    pub fn transfer(&self, call_id: CallId, target: &str) -> Result<(), SessionError> {
        let uri = self.config.outgoing_uri(target)?;
        Ok(self.endpoint.transfer(call_id, &uri)?)
    }

    pub fn transfer_attended(
        &self,
        call_id: CallId,
        consult_call_id: CallId,
    ) -> Result<(), SessionError> {
        Ok(self.endpoint.transfer_attended(call_id, consult_call_id)?)
    }

    /// Monitora o estado de um ramal (BLF). Devolve o id para `unwatch`.
    pub fn watch(&self, target: &str) -> Result<pjsua::BuddyId, SessionError> {
        let uri = self.config.dial_uri(target)?;
        Ok(self.endpoint.watch(self.acc_id, &uri)?)
    }

    pub fn unwatch(&self, buddy_id: pjsua::BuddyId) -> Result<(), SessionError> {
        Ok(self.endpoint.unwatch(buddy_id)?)
    }

    /// Grava a conversa em um arquivo novo `<dir>/<name>.wav` (permissão 0600; nunca
    /// sobrescreve). Devolve o caminho usado. Mexe em disco: não chamar da thread da interface.
    pub fn start_recording(
        &self,
        call_id: CallId,
        dir: &Path,
        name: &str,
    ) -> Result<PathBuf, SessionError> {
        let path = crate::recording::create_file(dir, name)
            .map_err(|e| SessionError::Recording(format!("{}: {e}", dir.display())))?;
        if let Err(e) = self.endpoint.start_recording(call_id, &path) {
            let _ = std::fs::remove_file(&path);
            return Err(e.into());
        }
        Ok(path)
    }

    /// Ver [`pjsua::Endpoint::sync_recording`].
    pub fn sync_recording(&self, call_id: CallId) {
        self.endpoint.sync_recording(call_id)
    }

    /// Fecha o arquivo da gravação. `false` se a chamada não estava sendo gravada.
    pub fn stop_recording(&self, call_id: CallId) -> bool {
        self.endpoint.stop_recording(call_id)
    }

    pub fn send_dtmf(&self, call_id: CallId, digits: &str) -> Result<(), SessionError> {
        Ok(self.endpoint.send_dtmf(call_id, digits)?)
    }

    /// Liga/desliga o toque de chamada (ignora o pedido se `audio.ringtone` estiver desligado).
    pub fn set_ringtone(&self, tone: Option<pjsua::Ringtone>) -> Result<(), SessionError> {
        let tone = tone.filter(|_| self.config.audio.ringtone);
        Ok(self.endpoint.set_ringtone(tone)?)
    }

    /// Toca o toque de chamada para teste (mesmo com `audio.ringtone` desligado) ou para.
    pub fn test_ringtone(&self, on: bool) -> Result<(), SessionError> {
        Ok(self
            .endpoint
            .set_ringtone(on.then_some(pjsua::Ringtone::Ring))?)
    }

    /// Volume do toque em % (100 = volume original, até 200), valendo na hora.
    pub fn set_ringtone_volume(&self, percent: u32) -> Result<(), SessionError> {
        Ok(self.endpoint.set_ringtone_volume(percent as f32 / 100.0)?)
    }

    /// Começa (`Some`) ou termina (`None`) o teste do microfone; o nome vazio é o padrão.
    pub fn mic_test(&self, device: Option<Option<&str>>) -> Result<(), SessionError> {
        match device {
            Some(d) => Ok(self.endpoint.start_mic_monitor(d)?),
            None => {
                self.endpoint.stop_mic_monitor();
                Ok(())
            }
        }
    }

    /// Níveis de áudio da chamada, de 0.0 a 1.0: `(microfone, fone)`.
    pub fn call_levels(&self) -> (f32, f32) {
        self.endpoint.call_levels()
    }

    /// Nível do microfone (0.0 a 1.0) desde a última leitura.
    pub fn mic_level(&self) -> f32 {
        self.endpoint.mic_level()
    }

    /// Ganho do microfone em % (100 = sem alteração, até 200).
    pub fn set_mic_gain(&self, percent: u32) -> Result<(), SessionError> {
        Ok(self.endpoint.set_mic_gain(percent as f32 / 100.0)?)
    }

    /// Volume do fone/alto-falante em % (100 = sem alteração, até 200).
    pub fn set_speaker_volume(&self, percent: u32) -> Result<(), SessionError> {
        Ok(self.endpoint.set_speaker_volume(percent as f32 / 100.0)?)
    }

    pub fn set_muted(&self, muted: bool) -> Result<(), SessionError> {
        Ok(self.endpoint.set_mic_muted(muted)?)
    }

    pub fn stats(&self, call_id: CallId) -> Option<CallStats> {
        self.endpoint.call_stats(call_id)
    }

    pub fn audio_devices(&self) -> Result<Vec<AudioDevice>, SessionError> {
        Ok(self.endpoint.audio_devices()?)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        drop(self.stop_watch.take());
        if let Some(w) = self.watcher.take() {
            let _ = w.join();
        }
    }
}

/// Lista os dispositivos de áudio sem uma sessão. Só funciona se NÃO houver outro
/// `Endpoint` ativo no processo (o pjsua só admite um); com o `Backend` rodando, use o
/// evento `BackendEvent::AudioDevices`.
pub fn enumerate_audio_devices() -> Result<Vec<pjsua::AudioDevice>, SessionError> {
    let (ep, _events) = Endpoint::new(EndpointConfig {
        null_audio: true,
        ..Default::default()
    })?;
    Ok(ep.audio_devices()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AudioSection;

    #[test]
    fn echo_settings_mapping() {
        let audio = AudioSection::default();
        let (e, tail) = echo_settings(&audio, &SessionOptions::default());
        assert_eq!(e.algorithm, pjsua::EchoAlgorithm::Webrtc3);
        assert!(e.noise_suppression);
        assert_eq!(tail, None);

        // sobrescritas de linha de comando vencem o arquivo
        let opts = SessionOptions {
            echo_canceller: Some(EchoCanceller::Speex),
            noise_suppression: Some(false),
            ..Default::default()
        };
        let (e, _) = echo_settings(&audio, &opts);
        assert_eq!(e.algorithm, pjsua::EchoAlgorithm::Speex);
        assert!(!e.noise_suppression);

        // "off" desliga o cancelador via tail 0
        let opts = SessionOptions {
            echo_canceller: Some(EchoCanceller::Off),
            ..Default::default()
        };
        assert_eq!(echo_settings(&audio, &opts).1, Some(0));
    }
}
