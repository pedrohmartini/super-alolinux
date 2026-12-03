//! O toque de chamada liga, troca, desliga e é destruído com o Endpoint sem erro,
//! e o sinal chega de fato ao dispositivo de som (medido no conference bridge).
//! (Um único teste: o pjsua só admite um Endpoint por processo.)

use pjsua::{Endpoint, EndpointConfig, Ringtone};
use pjsua_sys as sys;
use std::thread::sleep;
use std::time::Duration;

/// Nível (0..255) do sinal que o bridge entrega ao dispositivo de som.
fn level_to_sound_device() -> u32 {
    let (mut tx, mut rx) = (0u32, 0u32);
    // SAFETY: slot 0 é sempre o dispositivo de som; os ponteiros são locais.
    unsafe { sys::pjsua_conf_get_signal_level(0, &mut tx, &mut rx) };
    tx
}

#[test]
fn ringtone_plays_and_stops() {
    let (ep, _events) = Endpoint::new(EndpointConfig {
        null_audio: true,
        ..Default::default()
    })
    .expect("endpoint");

    sleep(Duration::from_millis(300));
    assert_eq!(level_to_sound_device(), 0, "silêncio antes do toque");

    ep.set_ringtone(Some(Ringtone::Ring)).unwrap();
    ep.set_ringtone(Some(Ringtone::Ring)).unwrap(); // repetir não faz nada
    let mut peak = 0;
    for _ in 0..30 {
        sleep(Duration::from_millis(20));
        peak = peak.max(level_to_sound_device());
    }
    assert!(peak > 0, "o toque deveria gerar sinal (pico {peak})");

    // Volume: trocar com o toque tocando recomeça o toque com a amplitude nova.
    let peak_at = |volume: f32| {
        ep.set_ringtone_volume(volume).unwrap();
        let mut p = 0;
        for _ in 0..30 {
            sleep(Duration::from_millis(20));
            p = p.max(level_to_sound_device());
        }
        p
    };
    let (low, normal) = (peak_at(0.2), peak_at(1.0));
    assert!(
        low > 0 && low < normal,
        "volume baixo deveria soar mais baixo (20%: {low}, 100%: {normal})"
    );
    ep.set_ringtone_volume(5.0).unwrap(); // acima do máximo: limitado, sem erro
    ep.set_ringtone_volume(1.0).unwrap();

    ep.set_ringtone(Some(Ringtone::Waiting)).unwrap();
    sleep(Duration::from_millis(100));
    ep.set_ringtone(None).unwrap();
    sleep(Duration::from_millis(300));
    assert_eq!(level_to_sound_device(), 0, "silêncio depois de parar");

    // Liga/desliga várias vezes e termina com o toque ligado: o Drop precisa limpar.
    for _ in 0..5 {
        ep.set_ringtone(Some(Ringtone::Ring)).unwrap();
        ep.set_ringtone(None).unwrap();
    }
    ep.set_ringtone(Some(Ringtone::Waiting)).unwrap();
    drop(ep);
}
