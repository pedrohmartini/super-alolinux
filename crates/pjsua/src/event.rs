use pjsua_sys as sys;
use std::fmt;

pub type AccountId = i32;
pub type CallId = i32;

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

/// Eventos emitidos pelos callbacks do PJSIP. Chegam por um canal, nunca com a UI bloqueada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
