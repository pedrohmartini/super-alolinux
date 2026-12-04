//! Lógica do Super AloLinux independente de interface: configuração e sessão SIP.

pub mod backend;
pub mod call_model;
pub mod config;
pub mod contacts;
pub mod dialing;
pub mod eventlog;
pub mod plugins;
pub mod quality;
pub mod reconnect;
pub mod recording;
pub mod secrets;
pub mod session;
pub mod store;
pub mod uri;
pub mod wifi;

pub use backend::{Backend, BackendEvent, Command};
pub use call_model::{
    call_ended_text, call_state_text, display_peer, format_duration, peer_number,
    registration_text, transfer_completed, CallInfo, CallModel, Direction, Notice, Registration,
};
pub use config::{Config, ConfigError, EchoCanceller};
pub use eventlog::EventLogConfig;
pub use pjsua::{
    pipewire_output_volume, AudioDevice, BuddyState, CallId, CallStats, Event, MwiSummary,
    OutputVolume, ReconnectCause, PIPEWIRE_NODE_PREFIX,
};
pub use quality::{fmt_decimal, fmt_ms, Cause, QualityMonitor, Rating, Summary};
pub use session::{enumerate_audio_devices, Session, SessionError, SessionOptions};
