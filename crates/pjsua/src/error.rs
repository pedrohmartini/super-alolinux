use crate::pjstr::from_pj;
use pjsua_sys as sys;
use std::fmt;

/// Erro do PJSIP (ou de validação do wrapper).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    /// `pj_status_t` original, ou `-1` para erros de validação do wrapper.
    pub status: i32,
    pub context: String,
    pub message: String,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub(crate) fn from_status(status: sys::pj_status_t, context: &str) -> Self {
        let mut buf = [0 as std::ffi::c_char; 160];
        // SAFETY: buf é válido para `len` bytes; a string retornada aponta para dentro dele.
        let s = unsafe { sys::pj_strerror(status, buf.as_mut_ptr(), buf.len() as _) };
        Error {
            status,
            context: context.to_string(),
            message: from_pj(&s),
        }
    }

    pub(crate) fn msg(context: &str, message: impl Into<String>) -> Self {
        Error {
            status: -1,
            context: context.to_string(),
            message: message.into(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.context, self.message)?;
        if self.status != -1 {
            write!(f, " (status {})", self.status)?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {}

pub(crate) fn check(status: sys::pj_status_t, context: &str) -> Result<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(Error::from_status(status, context))
    }
}
