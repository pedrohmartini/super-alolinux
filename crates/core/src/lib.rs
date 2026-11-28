//! Lógica do Super AloLinux independente de interface: configuração e sessão SIP.

pub mod config;
pub mod session;

pub use config::{Config, ConfigError};
pub use session::{Session, SessionError, SessionOptions};
