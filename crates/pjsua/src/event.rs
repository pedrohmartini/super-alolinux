use pjsua_sys as sys;
use std::fmt;

pub type AccountId = i32;
pub type CallId = i32;
pub type BuddyId = i32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallState {
    Null,
    Calling,
    Incoming,
    Early,
    Connecting,
    Confirmed,
    Disconnected,
}

impl CallState {
    pub(crate) fn from_raw(raw: sys::pjsip_inv_state) -> Self {
        match raw {
            sys::pjsip_inv_state_PJSIP_INV_STATE_CALLING => CallState::Calling,
            sys::pjsip_inv_state_PJSIP_INV_STATE_INCOMING => CallState::Incoming,
            sys::pjsip_inv_state_PJSIP_INV_STATE_EARLY => CallState::Early,
            sys::pjsip_inv_state_PJSIP_INV_STATE_CONNECTING => CallState::Connecting,
            sys::pjsip_inv_state_PJSIP_INV_STATE_CONFIRMED => CallState::Confirmed,
            sys::pjsip_inv_state_PJSIP_INV_STATE_DISCONNECTED => CallState::Disconnected,
            _ => CallState::Null,
        }
    }
}

impl fmt::Display for CallState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            CallState::Null => "NULL",
            CallState::Calling => "CALLING",
            CallState::Incoming => "INCOMING",
            CallState::Early => "EARLY",
            CallState::Connecting => "CONNECTING",
            CallState::Confirmed => "CONFIRMED",
            CallState::Disconnected => "DISCONNECTED",
        })
    }
}

/// Estado da mídia (áudio) de uma chamada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaStatus {
    None,
    Active,
    /// Nós colocamos a chamada em espera.
    LocalHold,
    /// O outro lado colocou a chamada em espera.
    RemoteHold,
    Error,
}

impl MediaStatus {
    pub(crate) fn from_raw(raw: sys::pjsua_call_media_status) -> Self {
        match raw {
            sys::pjsua_call_media_status_PJSUA_CALL_MEDIA_ACTIVE => MediaStatus::Active,
            sys::pjsua_call_media_status_PJSUA_CALL_MEDIA_LOCAL_HOLD => MediaStatus::LocalHold,
            sys::pjsua_call_media_status_PJSUA_CALL_MEDIA_REMOTE_HOLD => MediaStatus::RemoteHold,
            sys::pjsua_call_media_status_PJSUA_CALL_MEDIA_ERROR => MediaStatus::Error,
            _ => MediaStatus::None,
        }
    }
}

/// Estado de um ramal monitorado (BLF).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuddyState {
    /// Sem informação (assinatura pendente ou recusada pelo servidor).
    Unknown,
    Idle,
    /// Tocando (chamada entrando nele).
    Ringing,
    /// Em chamada.
    Busy,
}

/// Mensagens em espera (caixa postal), vindas de um NOTIFY `message-summary`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct MwiSummary {
    pub waiting: bool,
    pub new: u32,
    pub old: u32,
}

/// Interpreta o corpo `application/simple-message-summary` (RFC 3842).
pub fn parse_message_summary(body: &str) -> MwiSummary {
    let mut out = MwiSummary::default();
    for line in body.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let v = v.trim();
        match k.trim().to_ascii_lowercase().as_str() {
            "messages-waiting" => out.waiting = v.eq_ignore_ascii_case("yes"),
            "voice-message" => {
                // "novas/antigas (urgentes novas/urgentes antigas)"
                let head = v.split_whitespace().next().unwrap_or("");
                if let Some((n, o)) = head.split_once('/') {
                    out.new = n.parse().unwrap_or(0);
                    out.old = o.parse().unwrap_or(0);
                }
            }
            _ => {}
        }
    }
    out
}

/// Por que o softphone está tentando registrar de novo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconnectCause {
    /// O registro falhou ou caiu (servidor fora do ar, rede, timeout...).
    RegistrationLost,
    /// O endereço IP da máquina mudou, ou a rede voltou depois de cair.
    NetworkChanged,
    /// O computador voltou da suspensão.
    Resumed,
}

/// Eventos emitidos pelos callbacks do PJSIP. Chegam por um canal, nunca com a UI bloqueada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Não vem do PJSIP: é a camada de cima (`alolinux-core`) avisando que vai registrar de
    /// novo (`attempt` = número da próxima tentativa, `in_secs` = espera até ela).
    Reconnecting {
        attempt: u32,
        in_secs: u32,
        cause: ReconnectCause,
    },
    Registration {
        acc_id: AccountId,
        code: u16,
        reason: String,
        registered: bool,
    },
    IncomingCall {
        call_id: CallId,
        acc_id: AccountId,
        from: String,
    },
    CallState {
        call_id: CallId,
        state: CallState,
        status_code: u16,
        reason: String,
    },
    MediaState {
        call_id: CallId,
        status: MediaStatus,
    },
    /// Andamento de uma transferência que NÓS pedimos (código SIP do NOTIFY do REFER).
    TransferStatus {
        call_id: CallId,
        code: u16,
        text: String,
        finished: bool,
    },
    Dtmf {
        call_id: CallId,
        digit: char,
    },
    /// Mudança de estado de um ramal monitorado.
    Buddy {
        buddy_id: BuddyId,
        uri: String,
        state: BuddyState,
    },
    /// Caixa postal da conta mudou.
    Mwi {
        acc_id: AccountId,
        summary: MwiSummary,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_summary() {
        let m = parse_message_summary(
            "Messages-Waiting: yes\r\nMessage-Account: sip:*97@x\r\nVoice-Message: 2/5 (0/0)\r\n",
        );
        assert_eq!(
            m,
            MwiSummary {
                waiting: true,
                new: 2,
                old: 5
            }
        );
        let m = parse_message_summary("Messages-Waiting: no\r\nVoice-Message: 0/3 (0/0)\r\n");
        assert_eq!(
            m,
            MwiSummary {
                waiting: false,
                new: 0,
                old: 3
            }
        );
        assert_eq!(parse_message_summary(""), MwiSummary::default());
    }

    #[test]
    fn state_mapping() {
        assert_eq!(
            CallState::from_raw(sys::pjsip_inv_state_PJSIP_INV_STATE_CONFIRMED),
            CallState::Confirmed
        );
        assert_eq!(
            CallState::from_raw(sys::pjsip_inv_state_PJSIP_INV_STATE_DISCONNECTED),
            CallState::Disconnected
        );
        assert_eq!(CallState::from_raw(999), CallState::Null);
        assert_eq!(
            MediaStatus::from_raw(sys::pjsua_call_media_status_PJSUA_CALL_MEDIA_LOCAL_HOLD),
            MediaStatus::LocalHold
        );
        assert_eq!(
            MediaStatus::from_raw(sys::pjsua_call_media_status_PJSUA_CALL_MEDIA_REMOTE_HOLD),
            MediaStatus::RemoteHold
        );
        assert_eq!(MediaStatus::from_raw(77), MediaStatus::None);
        assert_eq!(CallState::Confirmed.to_string(), "CONFIRMED");
    }
}
