//! O toque pode sair por um dispositivo próprio, fora do da chamada.
//! Toca de verdade por ~1 s no dispositivo escolhido (padrão: o primeiro com saída; use
//! `ALOLINUX_TEST_RING_DEVICE` para escolher outro e `ALOLINUX_TEST_RING_VOLUME` (0.0 a 2.0)
//! para o volume; 0 deixa o toque inaudível). Por isso fica `#[ignore]`:
//!   cargo test -p pjsua --test ringtone_device -- --ignored

use pjsua::{Endpoint, EndpointConfig, Ringtone};
use std::thread::sleep;
use std::time::Duration;

#[test]
#[ignore = "toca som de verdade"]
fn ringtone_on_its_own_device() {
    let (probe, _e) = Endpoint::new(EndpointConfig {
        null_audio: true,
        ..Default::default()
    })
    .unwrap();
    let devices = probe.audio_devices().unwrap();
    drop(probe);
    let name = std::env::var("ALOLINUX_TEST_RING_DEVICE").unwrap_or_else(|_| {
        devices
            .iter()
            .find(|d| d.outputs > 0)
            .expect("nenhum dispositivo de saída")
            .name
            .clone()
    });
    println!("toque em: {name}");

    let (ep, _events) = Endpoint::new(EndpointConfig {
        null_audio: true, // a chamada (simulada) fica no áudio nulo; o toque vai pelo dispositivo real
        ringtone_device: Some(name),
        ..Default::default()
    })
    .unwrap();
    if let Some(v) = std::env::var("ALOLINUX_TEST_RING_VOLUME")
        .ok()
        .and_then(|v| v.parse::<f32>().ok())
    {
        ep.set_ringtone_volume(v).unwrap();
    }
    ep.set_ringtone(Some(Ringtone::Ring)).unwrap();
    sleep(Duration::from_millis(1200));
    ep.set_ringtone(Some(Ringtone::Waiting)).unwrap();
    sleep(Duration::from_millis(500));
    ep.set_ringtone(None).unwrap();
    ep.set_ringtone(Some(Ringtone::Ring)).unwrap();
    drop(ep); // com o toque ligado
}
