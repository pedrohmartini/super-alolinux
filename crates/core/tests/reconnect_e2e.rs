//! Reconexão automática com o PJSIP real contra o Asterisk de teste. A rede do computador não
//! é tocada: a sonda de suspensão/troca de IP é injetada (`start_with_net_check`).
//!
//!   docker compose -f docker/docker-compose.yml up -d --build
//!   cargo test -p alolinux-core --test reconnect_e2e -- --ignored --test-threads=1

use alolinux_core::reconnect::NetEvent;
use alolinux_core::{Config, Event, ReconnectCause, Session, SessionOptions};
use std::sync::mpsc::Receiver;
use std::sync::Mutex;
use std::time::{Duration, Instant};

// Um Endpoint por processo e o ramal só aceita um registro: testes em série.
static SERIAL: Mutex<()> = Mutex::new(());

fn config(password: &str) -> Config {
    let mut c = Config::new("127.0.0.1", "1001");
    c.account.password = Some(password.into());
    c
}

fn opts() -> SessionOptions {
    SessionOptions {
        null_audio: true,
        log_level: 1,
        ..Default::default()
    }
}

/// Sonda que devolve os eventos dados na N-ésima chamada (uma chamada por segundo).
fn probe(script: Vec<(u32, NetEvent)>) -> alolinux_core::session::NetCheck {
    let mut n = 0;
    Box::new(move || {
        n += 1;
        script.iter().find(|(at, _)| *at == n).map(|(_, e)| *e)
    })
}

/// Espera o evento que `pick` aceitar; falha, com o histórico, se estourar o tempo.
fn wait_for<T>(
    rx: &Receiver<Event>,
    log: &mut Vec<String>,
    secs: u64,
    what: &str,
    pick: impl Fn(&Event) -> Option<T>,
) -> T {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(ev) => {
                log.push(format!("{ev:?}"));
                if let Some(v) = pick(&ev) {
                    return v;
                }
            }
            Err(_) => panic!(
                "tempo esgotado esperando: {what}\neventos:\n{}",
                log.join("\n")
            ),
        }
    }
}

fn registered(ev: &Event) -> Option<()> {
    matches!(
        ev,
        Event::Registration {
            registered: true,
            ..
        }
    )
    .then_some(())
}

fn reconnecting(ev: &Event) -> Option<ReconnectCause> {
    match ev {
        Event::Reconnecting { cause, .. } => Some(*cause),
        _ => None,
    }
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn resume_and_network_change_register_again() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    // 3 s depois de iniciar "o computador acorda"; aos 12 s "o IP muda"
    let net = probe(vec![(3, NetEvent::Resumed), (12, NetEvent::Changed)]);
    let (session, rx) = Session::start_with_net_check(config("teste1001"), opts(), net).unwrap();
    let mut log = Vec::new();

    wait_for(&rx, &mut log, 15, "registro inicial", registered);

    let cause = wait_for(
        &rx,
        &mut log,
        10,
        "aviso de reconexão (suspensão)",
        reconnecting,
    );
    assert_eq!(cause, ReconnectCause::Resumed);
    wait_for(
        &rx,
        &mut log,
        15,
        "novo registro depois de acordar",
        registered,
    );

    let cause = wait_for(&rx, &mut log, 15, "aviso de reconexão (rede)", reconnecting);
    assert_eq!(cause, ReconnectCause::NetworkChanged);
    wait_for(
        &rx,
        &mut log,
        15,
        "novo registro depois da troca de rede",
        registered,
    );
    drop(session);
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn wrong_password_is_never_retried_even_when_the_network_changes() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let net = probe(vec![(2, NetEvent::Changed), (4, NetEvent::Resumed)]);
    let (session, rx) = Session::start_with_net_check(config("senha-errada"), opts(), net).unwrap();

    // 12 s de observação: a rede "mudou" duas vezes, e mesmo assim só pode haver UMA falha
    // (cada REGISTER com senha errada conta para o fail2ban do servidor).
    let mut failures = 0;
    let mut reconnects = 0;
    let end = Instant::now() + Duration::from_secs(12);
    while let Ok(ev) = rx.recv_timeout(end.saturating_duration_since(Instant::now())) {
        match ev {
            Event::Registration {
                registered: false,
                code,
                ..
            } => {
                assert_eq!(code, 401);
                failures += 1;
            }
            Event::Reconnecting { .. } => reconnects += 1,
            _ => {}
        }
    }
    drop(session);
    assert_eq!(failures, 1, "senha errada foi reenviada");
    assert_eq!(reconnects, 0, "não devia anunciar reconexão");
}
