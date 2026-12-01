//! Backend + CallModel contra o Asterisk de teste, como a interface os usará.
//!
//!   docker compose -f docker/docker-compose.yml up -d --build
//!   cargo test -p alolinux-core --test backend_e2e -- --ignored

use alolinux_core::{
    Backend, BackendEvent, CallModel, Command, Config, Notice, Registration, SessionOptions,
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
