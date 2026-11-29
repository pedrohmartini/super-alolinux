//! Sessão SIP: um endpoint pjsua + uma conta registrada. É a API usada pela CLI e pela GUI.

use crate::config::{Config, ConfigError, EchoAggressiveness, EchoCanceller, Srtp, Transport};
use pjsua::{AccountConfig, AudioDevice, CallId, CallStats, Endpoint, EndpointConfig, Event};
use std::fmt;
use std::sync::mpsc::Receiver;

#[derive(Debug)]
pub enum SessionError {
    Config(ConfigError),
    Sip(pjsua::Error),
}

impl fmt::Display for SessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SessionError::Config(e) => e.fmt(f),
            SessionError::Sip(e) => e.fmt(f),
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
    // Ordem importa: a conta é removida pelo Drop do endpoint, que deve ser o último.
    endpoint: Endpoint,
    acc_id: pjsua::AccountId,
    config: Config,
}

impl Session {
    pub fn start(
        config: Config,
        opts: SessionOptions,
    ) -> Result<(Session, Receiver<Event>), SessionError> {
        let password = crate::secrets::resolve_password_system(&config)?;
        let (echo, echo_tail_ms) = echo_settings(&config.audio, &opts);
        let ep_cfg = EndpointConfig {
            transport: map_transport(config.account.transport),
            tls_verify: config.network.tls_verify,
            tls_ca_file: config.network.tls_ca_file.clone(),
            local_port: config.network.local_port,
            codecs: config.codecs.clone(),
            capture_device: config.audio.capture_device.clone(),
            playback_device: config.audio.playback_device.clone(),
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

        Ok((
            Session {
                endpoint,
                acc_id,
                config,
            },
            rx,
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
        let uri = self.config.dial_uri(target)?;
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
        let uri = self.config.dial_uri(target)?;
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

    pub fn send_dtmf(&self, call_id: CallId, digits: &str) -> Result<(), SessionError> {
        Ok(self.endpoint.send_dtmf(call_id, digits)?)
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
