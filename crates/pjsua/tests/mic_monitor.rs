//! O medidor de nível do microfone abre, mede e fecha sem erro.
//! Abre o microfone de verdade por ~1 s (a luz de privacidade acende), por isso `#[ignore]`:
//!   cargo test -p pjsua --test mic_monitor -- --ignored --nocapture
//! Fale perto do microfone: o nível impresso deve passar de zero.

use pjsua::{Endpoint, EndpointConfig};
use std::thread::sleep;
use std::time::Duration;

#[test]
#[ignore = "abre o microfone"]
fn mic_monitor_measures() {
    let (ep, _events) = Endpoint::new(EndpointConfig {
        null_audio: true,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(ep.mic_level(), 0.0, "sem medição, nível zero");
    ep.start_mic_monitor(None).unwrap();
    let mut peak = 0.0f32;
    for _ in 0..25 {
        sleep(Duration::from_millis(60));
        let l = ep.mic_level();
        assert!((0.0..=1.0).contains(&l));
        peak = peak.max(l);
    }
    println!("pico do nível: {peak:.2}");
    ep.start_mic_monitor(None).unwrap(); // reiniciar não pode falhar
                                         // O ganho escala o nível medido e o mudo sempre vence.
    ep.set_mic_gain(0.0).unwrap();
    sleep(Duration::from_millis(100));
    assert_eq!(ep.mic_level(), 0.0, "ganho zero = barra zerada");
    ep.set_mic_gain(2.0).unwrap();
    ep.set_mic_gain(5.0).unwrap(); // acima do máximo: limitado, sem erro
    ep.set_mic_muted(true).unwrap();
    ep.set_mic_muted(false).unwrap();
    ep.stop_mic_monitor();
    assert_eq!(ep.mic_level(), 0.0);
    ep.start_mic_monitor(None).unwrap();
    drop(ep); // com a medição ligada
}
