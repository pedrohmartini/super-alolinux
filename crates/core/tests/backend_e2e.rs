//! Backend + CallModel contra o Asterisk de teste, como a interface os usará.
//!
//!   docker compose -f docker/docker-compose.yml up -d --build
//!   cargo test -p alolinux-core --test backend_e2e -- --ignored

use alolinux_core::{
    Backend, BackendEvent, CallModel, Command, Config, EventLogConfig, Notice, Registration,
    SessionOptions,
};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Mutex;
use std::time::{Duration, Instant};

// O pjsua só admite um Endpoint por vez (e o ramal 1001 só um registro): testes em série.
static SERIAL: Mutex<()> = Mutex::new(());

/// Aplica eventos ao modelo até `done` ser verdadeiro; falha (com o histórico) se estourar o tempo.
fn pump(
    rx: &Receiver<BackendEvent>,
    model: &mut CallModel,
    notices: &mut Vec<Notice>,
    secs: u64,
    what: &str,
    done: impl Fn(&CallModel, &[Notice]) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    let mut log = Vec::new();
    while !done(model, notices) {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok(ev) => {
                log.push(format!("{ev:?}"));
                notices.extend(model.apply(&ev, Instant::now()));
            }
            Err(_) => panic!(
                "tempo esgotado esperando: {what}\neventos:\n{}",
                log.join("\n")
            ),
        }
    }
}

/// Lê a gravação depois que o PJSIP termina de fechá-la (alguns ms depois do pedido) e
/// confere o cabeçalho WAV.
fn finished_wav(path: &std::path::Path) -> Vec<u8> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let wav = std::fs::read(path).unwrap();
        if wav.len() > 44 {
            let riff = u32::from_le_bytes(wav[4..8].try_into().unwrap()) as usize;
            if riff + 8 == wav.len() {
                assert_eq!(&wav[..4], b"RIFF");
                assert_eq!(&wav[8..12], b"WAVE");
                return wav;
            }
        }
        assert!(
            Instant::now() < deadline,
            "WAV incompleto: {} bytes",
            wav.len()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn quitting_while_recording_keeps_a_complete_file_with_the_remote_audio() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let cfg = Config::parse(
        "codecs = [\"PCMU\"]\n[account]\nserver = \"127.0.0.1\"\nusername = \"1001\"\npassword = \"teste1001\"\n",
    )
    .unwrap();
    let (tx, rx) = channel();
    let backend = Backend::spawn(
        cfg,
        SessionOptions {
            null_audio: true,
            ..Default::default()
        },
        move |ev| {
            let _ = tx.send(ev);
        },
    );
    let mut model = CallModel::new();
    let mut notices = Vec::new();
    pump(&rx, &mut model, &mut notices, 20, "registro", |m, _| {
        m.registration == Registration::Registered
    });
    // 601 toca uma gravação: há áudio de verdade vindo do outro lado
    backend.send(Command::Call("601".into()));
    pump(&rx, &mut model, &mut notices, 20, "atendida", |m, _| {
        m.current().is_some_and(|c| c.is_connected())
    });
    let id = model.current().unwrap().id;
    let dir = std::env::temp_dir().join(format!("alolinux-rec-quit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    backend.send(Command::StartRecording {
        call_id: id,
        dir: dir.clone(),
        name: "saida".into(),
    });
    pump(&rx, &mut model, &mut notices, 10, "gravando", |m, _| {
        m.is_recording(id)
    });
    std::thread::sleep(Duration::from_secs(4));
    drop(backend); // sair no meio da chamada
    let wav = finished_wav(&dir.join("saida.wav"));
    assert!(wav.len() > 3 * 32_000, "{} bytes", wav.len());
    let loud = wav[44..]
        .chunks_exact(2)
        .filter(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs() > 500)
        .count();
    assert!(loud > 4000, "só {loud} amostras com som");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn dial_echo_and_hangup_through_backend() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let cfg = Config::parse(
        r#"
codecs = ["PCMU"]
[account]
server = "127.0.0.1"
username = "1001"
password = "teste1001"
"#,
    )
    .unwrap();
    let (tx, rx) = channel();
    let backend = Backend::spawn(
        cfg,
        SessionOptions {
            null_audio: true,
            ..Default::default()
        },
        move |ev| {
            let _ = tx.send(ev);
        },
    );

    let mut model = CallModel::new();
    let mut notices = Vec::new();
    pump(&rx, &mut model, &mut notices, 20, "registro", |m, _| {
        m.registration == Registration::Registered
    });
    assert!(model.can_dial());

    backend.send(Command::Call("600".into()));
    pump(
        &rx,
        &mut model,
        &mut notices,
        20,
        "chamada atendida",
        |m, _| m.current().is_some_and(|c| c.is_connected()),
    );
    let call = model.current().cloned().unwrap();
    assert_eq!(call.peer, "600");
    assert!(!model.can_dial());

    // mudo + DTMF não devem gerar erro
    backend.send(Command::SetMuted(true));
    backend.send(Command::Dtmf(call.id, "12".into()));
    std::thread::sleep(Duration::from_millis(1500));

    // Gravação: começa durante a chamada de eco e continua até desligar.
    let dir = std::env::temp_dir().join(format!("alolinux-rec-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    backend.send(Command::StartRecording {
        call_id: call.id,
        dir: dir.clone(),
        name: "teste".into(),
    });
    pump(
        &rx,
        &mut model,
        &mut notices,
        10,
        "gravação iniciada",
        |m, _| m.is_recording(call.id),
    );
    // espera e retomada no meio da gravação não geram erro
    backend.send(Command::Hold(call.id));
    pump(&rx, &mut model, &mut notices, 10, "em espera", |m, _| {
        m.call(call.id).is_some_and(|c| c.on_hold)
    });
    backend.send(Command::Resume(call.id));
    pump(&rx, &mut model, &mut notices, 10, "retomada", |m, _| {
        m.call(call.id).is_some_and(|c| !c.on_hold)
    });
    std::thread::sleep(Duration::from_secs(2));

    // A qualidade do áudio é medida sozinha, a cada 2 s, enquanto a chamada dura.
    pump(
        &rx,
        &mut model,
        &mut notices,
        15,
        "leituras de qualidade",
        |m, _| m.quality(call.id).is_some_and(|q| q.points().len() >= 2),
    );
    let q = model.quality(call.id).unwrap();
    assert!(
        q.codec().is_some_and(|c| c.starts_with("PCMU")),
        "{:?}",
        q.codec()
    );
    // localhost, sem perda: a nota só pode ser ótima
    assert_eq!(q.rating(), Some(alolinux_core::Rating::Excellent), "{q:?}");
    assert!(q.last().unwrap().loss_pct < 1.0, "{q:?}");

    backend.send(Command::Hangup(call.id));
    pump(
        &rx,
        &mut model,
        &mut notices,
        20,
        "fim da chamada",
        |_, n| n.iter().any(|x| matches!(x, Notice::CallEnded { .. })),
    );
    assert!(model.can_dial());
    assert!(!model.muted);
    // desligar fecha o arquivo: WAV completo, com o tamanho certo no cabeçalho
    let saved = dir.join("teste.wav");
    pump(
        &rx,
        &mut model,
        &mut notices,
        10,
        "gravação salva",
        |_, n| n.contains(&Notice::RecordingSaved(saved.clone())),
    );
    let wav = finished_wav(&saved);
    // mais de 2 s de áudio a 16 kHz, 16 bits, mono
    assert!(wav.len() > 2 * 32_000, "{} bytes", wav.len());
    let _ = std::fs::remove_dir_all(&dir);
    // o resumo da chamada fica disponível depois de desligar
    let summary = model
        .last_ended_quality(call.id)
        .and_then(|q| q.summary())
        .expect("resumo de qualidade");
    assert!(
        summary.samples >= 2 && summary.loss_pct < 1.0,
        "{summary:?}"
    );
    assert!(
        !notices.iter().any(|n| matches!(n, Notice::Error(_))),
        "{notices:?}"
    );
    let ended = notices
        .iter()
        .find_map(|n| match n {
            Notice::CallEnded { duration, .. } => Some(*duration),
            _ => None,
        })
        .unwrap();
    assert!(
        ended.is_some_and(|d| d >= Duration::from_secs(1)),
        "{ended:?}"
    );
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn dialing_a_missing_extension_reports_the_end_of_the_call() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let cfg = Config::parse(
        "[account]\nserver = \"127.0.0.1\"\nusername = \"1001\"\npassword = \"teste1001\"\n",
    )
    .unwrap();
    let (tx, rx) = channel();
    let backend = Backend::spawn(
        cfg,
        SessionOptions {
            null_audio: true,
            ..Default::default()
        },
        move |ev| {
            let _ = tx.send(ev);
        },
    );
    let mut model = CallModel::new();
    let mut notices = Vec::new();
    pump(&rx, &mut model, &mut notices, 20, "registro", |m, _| {
        m.registration == Registration::Registered
    });
    backend.send(Command::Call("9999".into()));
    pump(
        &rx,
        &mut model,
        &mut notices,
        20,
        "fim da chamada",
        |_, n| n.iter().any(|x| matches!(x, Notice::CallEnded { .. })),
    );
    let Some(Notice::CallEnded {
        duration, reason, ..
    }) = notices
        .iter()
        .find(|n| matches!(n, Notice::CallEnded { .. }))
    else {
        unreachable!()
    };
    assert_eq!(*duration, None);
    assert!(reason.contains("Not Found"), "{reason}");
    assert!(model.can_dial());
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn example_plugin_records_a_real_call() {
    use alolinux_core::plugins::{CallFeed, PluginDirs, PluginHost};
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let data = std::env::temp_dir().join(format!("alolinux-plugin-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data);
    let dirs = PluginDirs::new(data.clone());
    let example = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/plugins/registro-ligacoes");
    dirs.install(&example).unwrap();
    dirs.set_enabled("registro-ligacoes", true).unwrap();
    let host = PluginHost::spawn(dirs.clone(), |_| {});

    let cfg = Config::parse(
        r#"
codecs = ["PCMU"]
[account]
server = "127.0.0.1"
username = "1001"
password = "teste1001"
"#,
    )
    .unwrap();
    let (tx, rx) = channel();
    let backend = Backend::spawn(
        cfg,
        SessionOptions {
            null_audio: true,
            ..Default::default()
        },
        move |ev| {
            let _ = tx.send(ev);
        },
    );

    // Como a janela faz: modelo → avisos → eventos dos plugins.
    let mut model = CallModel::new();
    let mut feed = CallFeed::default();
    let mut hung_up = false;
    let mut connected_since = None;
    let deadline = Instant::now() + Duration::from_secs(40);
    let mut ended = false;
    while !ended {
        assert!(Instant::now() < deadline, "tempo esgotado: {model:?}");
        if let Ok(ev) = rx.recv_timeout(Duration::from_millis(100)) {
            let was = model.registration.clone();
            let notices = model.apply(&ev, Instant::now());
            for e in feed.observe(&model, &notices, None, "1001", 1) {
                host.send(e);
            }
            if was != Registration::Registered && model.registration == Registration::Registered {
                backend.send(Command::Call("600".into()));
            }
            ended = notices
                .iter()
                .any(|n| matches!(n, Notice::CallEnded { .. }));
        }
        if let Some(c) = model.current().filter(|c| c.is_connected()) {
            let since = *connected_since.get_or_insert_with(Instant::now);
            if !hung_up && since.elapsed() > Duration::from_secs(2) {
                backend.send(Command::Hangup(c.id));
                hung_up = true;
            }
        }
    }
    drop(host); // entrega o que está na fila
    let text = std::fs::read_to_string(dirs.data("registro-ligacoes").join("ligacoes.jsonl"))
        .expect("o plugin gravou o arquivo");
    println!("{text}");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 4, "{text}");
    for (line, event) in lines
        .iter()
        .zip(["hello", "call_started", "call_answered", "call_ended"])
    {
        assert!(
            line.starts_with(&format!("{{\"event\":\"{event}\"")),
            "{line}"
        );
    }
    assert!(lines[3].contains("\"number\":\"600\""));
    assert!(lines[3].contains("\"outcome\":\"answered\""));
    let _ = std::fs::remove_dir_all(&data);
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn event_log_records_the_server_answer_of_a_failed_and_an_answered_call() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let cfg = Config::parse(
        "codecs = [\"PCMU\"]\n[account]\nserver = \"127.0.0.1\"\nusername = \"1001\"\npassword = \"teste1001\"\n",
    )
    .unwrap();
    let path = std::env::temp_dir().join(format!("alolinux-eventlog-{}.log", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let (tx, rx) = channel();
    let backend = Backend::spawn(
        cfg,
        SessionOptions {
            null_audio: true,
            event_log: Some(EventLogConfig {
                path: path.clone(),
                clock: || "agora".to_string(),
            }),
            ..Default::default()
        },
        move |ev| {
            let _ = tx.send(ev);
        },
    );
    let mut model = CallModel::new();
    let mut notices = Vec::new();
    let ended = |n: &[Notice]| {
        n.iter()
            .filter(|n| matches!(n, Notice::CallEnded { .. }))
            .count()
    };
    pump(&rx, &mut model, &mut notices, 20, "registro", |m, _| {
        m.registration == Registration::Registered
    });
    backend.send(Command::Call("987654".into())); // não existe no plano de discagem
    pump(&rx, &mut model, &mut notices, 20, "falha", |_, n| {
        ended(n) == 1
    });
    backend.send(Command::Call("600".into()));
    pump(&rx, &mut model, &mut notices, 20, "atendida", |m, _| {
        m.current().is_some_and(|c| c.is_connected())
    });
    backend.send(Command::Hangup(model.current().unwrap().id));
    pump(&rx, &mut model, &mut notices, 20, "fim", |_, n| {
        ended(n) == 2
    });
    drop(backend);
    let text = std::fs::read_to_string(&path).unwrap();
    println!("{text}");
    for expected in [
        "Ramal registrado: 200",
        "Você ligou para 987654",
        "(404 Not Found): número não encontrado",
        "Conversa iniciada",
        "Comando: desligar",
        "Encerrada após",
        "Sessão SIP encerrada",
    ] {
        assert!(text.contains(expected), "faltou {expected:?}:\n{text}");
    }
    assert!(!text.contains("teste1001"), "a senha vazou:\n{text}");
    std::fs::remove_file(&path).unwrap();
}
