//! Prova de vida: ciclo create → init → start → destroy do pjsua, e versão linkada.

use pjsua_sys::*;
use std::ffi::CStr;

fn check(status: pj_status_t, what: &str) {
    assert_eq!(
        status, pj_constants__PJ_SUCCESS as pj_status_t,
        "{what} falhou (status {status})"
    );
}

#[test]
fn endpoint_lifecycle() {
    unsafe {
        let ver = CStr::from_ptr(pj_get_version()).to_str().unwrap();
        assert_eq!(ver, "2.18");

        check(pjsua_create(), "pjsua_create");

        let mut cfg = std::mem::MaybeUninit::<pjsua_config>::uninit();
        pjsua_config_default(cfg.as_mut_ptr());
        let mut ua = cfg.assume_init();
        ua.max_calls = 4;

        let mut mcfg = std::mem::MaybeUninit::<pjsua_media_config>::uninit();
        pjsua_media_config_default(mcfg.as_mut_ptr());
        let media = mcfg.assume_init();

        check(pjsua_init(&ua, std::ptr::null(), &media), "pjsua_init");

        // Transporte UDP em porta efêmera (sem exigir 5060 livre).
        let mut tcfg = std::mem::MaybeUninit::<pjsua_transport_config>::uninit();
        pjsua_transport_config_default(tcfg.as_mut_ptr());
        let mut t = tcfg.assume_init();
        t.port = 0;
        let mut tid: pjsua_transport_id = -1;
        check(
            pjsua_transport_create(pjsip_transport_type_e_PJSIP_TRANSPORT_UDP, &t, &mut tid),
            "transporte UDP",
        );

        check(pjsua_start(), "pjsua_start");

        // Codecs esperados disponíveis: PCMU, PCMA, G722 e opus.
        let mut codecs: [pjsua_codec_info; 32] = std::mem::zeroed();
        let mut count: u32 = 32;
        check(
            pjsua_enum_codecs(codecs.as_mut_ptr(), &mut count),
            "enum codecs",
        );
        let names: Vec<String> = codecs[..count as usize]
            .iter()
            .map(|c| {
                let s = std::slice::from_raw_parts(
                    c.codec_id.ptr as *const u8,
                    c.codec_id.slen as usize,
                );
                String::from_utf8_lossy(s).to_lowercase()
            })
            .collect();
        for want in ["pcmu", "pcma", "g722", "opus"] {
            assert!(
                names.iter().any(|n| n.starts_with(want)),
                "codec {want} ausente: {names:?}"
            );
        }

        check(pjsua_destroy(), "pjsua_destroy");
    }
}
