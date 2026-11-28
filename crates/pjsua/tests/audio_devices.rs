//! Seleção de dispositivos ALSA sem abrir o hardware (NO_IMMEDIATE_OPEN).
//! Um único #[test]: o pjsua só admite um Endpoint por processo.

use pjsua::{Endpoint, EndpointConfig};

#[test]
fn device_selection() {
    // 1) Dispositivo inexistente deve falhar com mensagem clara.
    let bad = EndpointConfig {
        capture_device: Some("dispositivo-que-nao-existe-xyz".into()),
        ..Default::default()
    };
    let err = Endpoint::new(bad).err().expect("deveria falhar");
    assert!(err.message.contains("nenhum dispositivo"), "{err}");

    // 2) Com a lista real do sistema: escolhe um dispositivo de entrada e um de saída.
    let (ep, _rx) = Endpoint::new(EndpointConfig::default()).unwrap();
    let devs = ep.audio_devices().unwrap();
    let input = devs.iter().find(|d| d.inputs > 0);
    let output = devs.iter().find(|d| d.outputs > 0);
    if let (Some(i), Some(o)) = (input, output) {
        // por id numérico (sempre inequívoco) — não abre o áudio
        ep.set_audio_devices(Some(&i.id.to_string()), Some(&o.id.to_string()))
            .unwrap();
    } else {
        eprintln!("sem dispositivos de áudio neste ambiente: parte 2 ignorada");
    }
    // sem nada a definir é um no-op
    ep.set_audio_devices(None, None).unwrap();
}
