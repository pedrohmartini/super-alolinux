//! Mede, offline, o que cada algoritmo de eco/ruído faz com sinais sintéticos (16 kHz).
//! (Um único teste: o pjsua só admite um Endpoint por processo.)
//!
//! Cenários independentes (cada um com seu próprio estado do cancelador), todos com fundo
//! CONTÍNUO, porque esses supressores se adaptam ao longo de segundos:
//!   A) só ruído branco constante;
//!   B) ruído branco constante + rajadas de voz sintética (1 s ligada / 1 s desligada);
//!   C) fala de fundo contínua ("babble": 3 vozes) + as mesmas rajadas de voz.
//! Mede-se a variação de nível (dB) do fundo e da voz depois de 4 s de adaptação.
//!
//! Não substitui ouvir uma chamada real: é sinal sintético, não a sua sala nem a sua voz.

use pjsua::{EchoAggressiveness, EchoAlgorithm, EchoConfig, Endpoint, EndpointConfig};
use pjsua_sys as sys;
use std::f64::consts::PI;

const RATE: u32 = 16_000;
const FRAME: usize = 160; // 10 ms
const SEC: usize = RATE as usize;
const TOTAL_SECS: usize = 14;
const WARMUP_SECS: usize = 4;
const NOISE_AMP: f64 = 1500.0; // ruído branco uniforme, RMS ≈ 866
const SPEECH_AMP: f64 = 6000.0;
const BABBLE_AMP: f64 = 2500.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Background {
    WhiteNoise,
    Babble,
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
    }
}

/// Uma "voz": harmônicos de `f0` com envelope de sílabas de `syl` Hz.
fn voice(t: f64, f0: f64, syl: f64) -> f64 {
    let env = 0.5 * (1.0 + (2.0 * PI * syl * t).sin());
    let tone: f64 = (1..=8)
        .map(|h| (2.0 * PI * f0 * h as f64 * t).sin() / h as f64)
        .sum();
    env * tone / 2.0
}

/// Retorna o sinal e, por amostra, se a voz em primeiro plano está ligada.
fn make_signal(bg: Background, with_speech: bool) -> (Vec<i16>, Vec<bool>) {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut sig = Vec::new();
    let mut fg = Vec::new();
    for n in 0..TOTAL_SECS * SEC {
        let t = n as f64 / RATE as f64;
        let mut v = match bg {
            Background::WhiteNoise => NOISE_AMP * rng.next(),
            // três "pessoas" ao fundo, com timbres e ritmos diferentes
            Background::Babble => {
                BABBLE_AMP * (voice(t, 110.0, 3.0) + voice(t, 190.0, 4.5) + voice(t, 260.0, 5.5))
                    / 2.0
            }
        };
        let speaking = with_speech && (n / SEC) % 2 == 1;
        if speaking {
            v += SPEECH_AMP * voice(t, 140.0, 4.0);
        }
        sig.push(v.clamp(-32768.0, 32767.0) as i16);
        fg.push(speaking);
    }
    (sig, fg)
}

fn rms(v: &[i16]) -> f64 {
    (v.iter().map(|&x| (x as f64).powi(2)).sum::<f64>() / v.len().max(1) as f64).sqrt()
}

fn db(ratio: f64) -> f64 {
    20.0 * ratio.max(1e-9).log10()
}

/// Variação de nível (dB; negativo = reduziu) do fundo (sem voz) e da voz em primeiro plano.
struct Measure {
    background: f64,
    speech: Option<f64>,
}

unsafe fn process(options: u32, input: &[i16], fg: &[bool]) -> Option<Measure> {
    let pool = sys::pjsua_pool_create(c"ectest".as_ptr(), 8000, 8000);
    let mut echo: *mut sys::pjmedia_echo_state = std::ptr::null_mut();
    let st = sys::pjmedia_echo_create2(pool, RATE, 1, FRAME as u32, 200, 0, options, &mut echo);
    if st != 0 {
        sys::pj_pool_release(pool);
        return None;
    }
    let play = vec![0i16; FRAME]; // sem sinal do interlocutor: só captura
    let mut out = Vec::with_capacity(input.len());
    for chunk in input.chunks(FRAME) {
        let mut rec = chunk.to_vec();
        let r = sys::pjmedia_echo_cancel(
            echo,
            rec.as_mut_ptr(),
            play.as_ptr(),
            0,
            std::ptr::null_mut(),
        );
        assert_eq!(r, 0, "pjmedia_echo_cancel falhou");
        out.extend_from_slice(&rec);
    }
    sys::pjmedia_echo_destroy(echo);
    sys::pj_pool_release(pool);

    let skip = WARMUP_SECS * SEC;
    let level = |want_fg: bool| -> Option<f64> {
        let pick = |s: &[i16]| -> Vec<i16> {
            s.iter()
                .zip(fg)
                .skip(skip)
                .filter(|(_, &f)| f == want_fg)
                .map(|(&x, _)| x)
                .collect()
        };
        let i = pick(input);
        (!i.is_empty()).then(|| db(rms(&pick(&out)) / rms(&i)))
    };
    Some(Measure {
        background: level(false)?,
        speech: level(true),
    })
}

fn cfg(algorithm: EchoAlgorithm, ns: bool, aggr: EchoAggressiveness) -> EchoConfig {
    EchoConfig {
        algorithm,
        noise_suppression: ns,
        aggressiveness: aggr,
        auto_gain: false,
    }
}

#[test]
fn processing_effect_by_algorithm() {
    let (_ep, _rx) = Endpoint::new(EndpointConfig {
        null_audio: true,
        ..Default::default()
    })
    .unwrap();

    use EchoAggressiveness as Ag;
    use EchoAlgorithm as Alg;
    let cases = [
        ("speex", cfg(Alg::Speex, true, Ag::Default)),
        ("webrtc3 + NS", cfg(Alg::Webrtc3, true, Ag::Default)),
        ("webrtc3 sem NS", cfg(Alg::Webrtc3, false, Ag::Default)),
        ("webrtc + NS", cfg(Alg::Webrtc, true, Ag::Default)),
        (
            "webrtc + NS, eco conservador",
            cfg(Alg::Webrtc, true, Ag::Conservative),
        ),
        (
            "webrtc + NS, eco agressivo",
            cfg(Alg::Webrtc, true, Ag::Aggressive),
        ),
    ];
    let a = make_signal(Background::WhiteNoise, false);
    let b = make_signal(Background::WhiteNoise, true);
    let c = make_signal(Background::Babble, true);

    println!(
        "\n{:<30} | {:>9} | {:>9} {:>9} | {:>9} {:>9}",
        "variação de nível (dB)", "A:ruído", "B:ruído", "B:voz", "C:fundo", "C:voz"
    );
    println!(
        "{:<30} | {:>9} | {:>19} | {:>19}",
        "", "contínuo", "ruído + voz", "fala fundo + voz"
    );
    let mut res = std::collections::HashMap::new();
    for (name, e) in &cases {
        let run = |sc: &(Vec<i16>, Vec<bool>)| {
            unsafe { process(e.options(), &sc.0, &sc.1) }
                .unwrap_or_else(|| panic!("{name}: algoritmo não suportado neste build"))
        };
        let (ma, mb, mc) = (run(&a), run(&b), run(&c));
        println!(
            "{:<30} | {:>9.1} | {:>9.1} {:>9.1} | {:>9.1} {:>9.1}",
            name,
            ma.background,
            mb.background,
            mb.speech.unwrap(),
            mc.background,
            mc.speech.unwrap()
        );
        res.insert(*name, (ma, mb, mc));
    }

    // Só o que é robusto: a flag de NS do AEC3 faz diferença no ruído constante, e a voz
    // em primeiro plano nunca é apagada.
    let (a3, ..) = &res["webrtc3 + NS"];
    let (a3off, ..) = &res["webrtc3 sem NS"];
    assert!(
        a3.background < a3off.background - 3.0,
        "NS do AEC3 deveria reduzir o ruído constante ≥3 dB a mais que sem NS ({:.1} vs {:.1})",
        a3.background,
        a3off.background
    );
    for (name, (_, mb, mc)) in &res {
        for (cenario, m) in [("B", mb), ("C", mc)] {
            let v = m.speech.unwrap();
            assert!(
                v > -6.0,
                "{name} / {cenario}: voz atenuada demais ({v:.1} dB)"
            );
        }
    }
}
