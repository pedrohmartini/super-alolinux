//! Conversões entre `&str` e `pj_str_t` (que não é terminada em NUL).
use pjsua_sys as sys;

/// Cria um `pj_str_t` que APONTA para os bytes de `s`. `s` precisa viver mais que o uso.
pub(crate) fn to_pj(s: &str) -> sys::pj_str_t {
    sys::pj_str_t {
        ptr: s.as_ptr() as *mut std::ffi::c_char,
        slen: s.len() as sys::pj_ssize_t,
    }
}

pub(crate) fn from_pj(s: &sys::pj_str_t) -> String {
    if s.ptr.is_null() || s.slen <= 0 {
        return String::new();
    }
    // SAFETY: o PJSIP garante que `ptr` aponta para `slen` bytes válidos.
    let bytes = unsafe { std::slice::from_raw_parts(s.ptr as *const u8, s.slen as usize) };
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let s = String::from("sip:1001@exemplo.com");
        assert_eq!(from_pj(&to_pj(&s)), s);
    }

    #[test]
    fn empty_and_null() {
        assert_eq!(from_pj(&to_pj("")), "");
        let nul = sys::pj_str_t {
            ptr: std::ptr::null_mut(),
            slen: 5,
        };
        assert_eq!(from_pj(&nul), "");
    }
}
