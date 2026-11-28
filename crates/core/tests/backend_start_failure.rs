//! Falha de inicialização deve chegar como evento (e não travar nem derrubar a interface).
//! Um arquivo próprio: o pjsua só admite um Endpoint por processo.

use alolinux_core::{Backend, BackendEvent, CallModel, Config, Registration};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

#[test]
fn start_failure_is_reported_as_event() {
    let cfg = Config::parse(
        r#"
[account]
server = "127.0.0.1"
username = "1001"
password = "x"

[audio]
capture_device = "dispositivo-que-nao-existe-xyz"
"#,
    )
    .unwrap();
    let (tx, rx) = channel();
    let _backend = Backend::spawn(cfg, Default::default(), move |ev| {
        let _ = tx.send(ev);
    });

    let ev = rx
        .recv_timeout(Duration::from_secs(20))
        .expect("sem evento");
    let BackendEvent::StartFailed(msg) = &ev else {
        panic!("esperava StartFailed, veio {ev:?}");
    };
    assert!(msg.contains("nenhum dispositivo"), "{msg}");

    let mut model = CallModel::new();
    model.apply(&ev, Instant::now());
    assert_eq!(model.registration, Registration::StartFailed(msg.clone()));
    assert!(!model.can_dial());
}
