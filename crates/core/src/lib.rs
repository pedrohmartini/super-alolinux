//! Lógica do Super AloLinux independente de interface: configuração e sessão SIP.

pub mod config;
pub mod session;

pub use config::{Config, ConfigError, EchoCanceller};
pub use session::{Session, SessionError, SessionOptions};
