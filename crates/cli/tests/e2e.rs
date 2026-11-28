//! Testes de ponta a ponta contra o Asterisk de teste (docker/).
//!
//!   docker compose -f docker/docker-compose.yml up -d --build
//!   cargo test -p alolinux-cli -- --ignored --test-threads=1
//!
//! Usam áudio nulo (sem placa de som) e conferem pacotes RTP nos dois sentidos.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Mutex;
use std::time::{Duration, Instant};

// Os ramais de teste são únicos (max_contacts=1): nada de rodar testes em paralelo.
static SERIAL: Mutex<()> = Mutex::new(());

fn config_file(name: &str, codecs: &str) -> PathBuf {
    let server = std::env::var("ALOLINUX_E2E_SERVER").unwrap_or_else(|_| "127.0.0.1".into());
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("e2e-{name}.toml"));
    let codecs_toml = codecs
        .split(',')
        .map(|c| format!("\"{c}\""))
        .collect::<Vec<_>>()
        .join(", ");
    // Sem senha no arquivo: ela vai pela variável de ambiente.
    std::fs::write(
        &path,
        format!(
            "codecs = [{codecs_toml}]\n[account]\nserver = \"{server}\"\nusername = \"{name}\"\n"
        ),
    )
    .unwrap();
    path
}

fn command(ext: &str, password: &str, codecs: &str, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_alolinux"));
    c.arg("--config")
        .arg(config_file(ext, codecs))
        .arg("run")
        .arg("--null-audio")
        .args(args)
        .env("ALOLINUX_PASSWORD", password)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    c
}

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn finish(child: Child, timeout: Duration) -> Run {
    let start = Instant::now();
    let mut child = child;
    loop {
        if child.try_wait().unwrap().is_some() {
            break;
        }
        if start.elapsed() > timeout {
            let _ = child.kill();
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let out = child.wait_with_output().unwrap();
    Run {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// Lê `rx_pkts=` e `tx_pkts=` da linha `[stats]`.
fn stats(out: &str) -> (u32, u32) {
    let line = out
        .lines()
        .find(|l| l.starts_with("[stats]"))
        .unwrap_or_else(|| panic!("sem linha [stats] na saída:\n{out}"));
    let field = |name: &str| -> u32 {
        line.split_whitespace()
            .find_map(|w| w.strip_prefix(name))
            .and_then(|v| v.parse().ok())
            .unwrap_or_else(|| panic!("campo {name} ausente em {line:?}"))
    };
    (field("rx_pkts="), field("tx_pkts="))
}

fn lines_of(child: &mut Child) -> Receiver<String> {
    let (tx, rx) = channel();
    let out = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        for l in BufReader::new(out).lines().map_while(Result::ok) {
            if tx.send(l).is_err() {
                break;
            }
        }
    });
    rx
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn echo_call_has_rtp_both_ways() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let child = command(
        "1001",
        "teste1001",
        "G722,PCMA,PCMU",
        &["--call", "600", "--duration", "3"],
    )
    .spawn()
    .unwrap();
    let r = finish(child, Duration::from_secs(40));
    assert_eq!(
        r.code,
        Some(0),
        "stdout:\n{}\nstderr:\n{}",
        r.stdout,
        r.stderr
    );
    assert!(r.stdout.contains("estado: CONFIRMED"), "{}", r.stdout);
    let (rx, tx) = stats(&r.stdout);
    // ~50 pacotes/s em 3 s; basta provar que fluiu nos dois sentidos.
    assert!(tx > 20, "tx_pkts={tx}\n{}", r.stdout);
    assert!(
        rx > 20,
        "rx_pkts={rx} (o eco devolveu o áudio?)\n{}",
        r.stdout
    );
}

/// Liga 1001 → 1002 permitindo só `codec` nos dois lados e confere o codec negociado.
fn two_extension_call(codec: &str, expected: &str) {
    let mut callee = command(
        "1002",
        "teste1002",
        codec,
        &["--auto-answer", "--exit-after-call"],
    )
    .spawn()
    .unwrap();
    let lines = lines_of(&mut callee);
    let mut callee_log = String::new();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match lines.recv_timeout(left) {
            Ok(l) => {
                callee_log.push_str(&l);
                callee_log.push('\n');
                if l.contains("registrado") && !l.contains("NÃO") {
                    break;
                }
            }
            Err(_) => {
                let _ = callee.kill();
                panic!("1002 não registrou:\n{callee_log}");
            }
        }
    }

    let caller = command(
        "1001",
        "teste1001",
        codec,
        &["--call", "1002", "--duration", "3"],
    )
    .spawn()
    .unwrap();
    let caller_run = finish(caller, Duration::from_secs(40));

    // Recolhe o resto da saída do callee até ele encerrar.
    let end = Instant::now() + Duration::from_secs(15);
    while let Ok(l) = lines.recv_timeout(end.saturating_duration_since(Instant::now())) {
        callee_log.push_str(&l);
        callee_log.push('\n');
    }
    let callee_status = callee.wait().unwrap();

    assert_eq!(
        caller_run.code,
        Some(0),
        "caller stdout:\n{}\nstderr:\n{}",
        caller_run.stdout,
        caller_run.stderr
    );
    assert!(caller_run.stdout.contains("estado: CONFIRMED"));
    let (rx, tx) = stats(&caller_run.stdout);
    assert!(tx > 20 && rx > 20, "rx={rx} tx={tx}\n{}", caller_run.stdout);
    assert!(
        caller_run.stdout.contains(&format!("codec={expected}")),
        "esperava codec {expected}:\n{}",
        caller_run.stdout
    );

    assert!(callee_status.success(), "callee:\n{callee_log}");
    assert!(
        callee_log.contains("atendida automaticamente"),
        "{callee_log}"
    );
    assert!(callee_log.contains("estado: CONFIRMED"), "{callee_log}");
    assert!(callee_log.contains("estado: DISCONNECTED"), "{callee_log}");
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn call_between_extensions_with_each_codec() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    for (codec, expected) in [
        ("PCMU", "PCMU/8000"),
        ("PCMA", "PCMA/8000"),
        ("G722", "G722/16000"),
        ("opus", "opus/48000"),
    ] {
        two_extension_call(codec, expected);
    }
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn wrong_password_fails_registration() {
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let child = command("1001", "senha-errada", "PCMU", &["--call", "600"])
        .spawn()
        .unwrap();
    let r = finish(child, Duration::from_secs(40));
    assert_eq!(
        r.code,
        Some(2),
        "stdout:\n{}\nstderr:\n{}",
        r.stdout,
        r.stderr
    );
    assert!(r.stderr.contains("falha no registro"), "{}", r.stderr);
    assert!(!r.stdout.contains("CONFIRMED"));
}

fn wait_for(rx: &Receiver<String>, log: &mut String, needle: &str, secs: u64) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(l) => {
                log.push_str(&l);
                log.push('\n');
                if l.contains(needle) {
                    return;
                }
            }
            Err(_) => panic!("não apareceu {needle:?} a tempo. Saída:\n{log}"),
        }
    }
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn dtmf_and_mute_through_console() {
    use std::io::Write;
    let _g = SERIAL.lock().unwrap_or_else(|e| e.into_inner());

    let mut callee = command(
        "1002",
        "teste1002",
        "PCMU",
        &["--auto-answer", "--exit-after-call"],
    )
    .spawn()
    .unwrap();
    let callee_rx = lines_of(&mut callee);
    let mut callee_log = String::new();
    wait_for(&callee_rx, &mut callee_log, "registrado", 20);

    // Chamador interativo: comandos digitados no console.
    let mut caller = command("1001", "teste1001", "PCMU", &[]).spawn().unwrap();
    let caller_rx = lines_of(&mut caller);
    let mut caller_log = String::new();
    let mut stdin = caller.stdin.take().unwrap();
    wait_for(&caller_rx, &mut caller_log, "registrado", 20);

    writeln!(stdin, "ligar 1002").unwrap();
    wait_for(&caller_rx, &mut caller_log, "estado: CONFIRMED", 20);
    writeln!(stdin, "mudo").unwrap();
    writeln!(stdin, "voz").unwrap();
    writeln!(stdin, "dtmf 123*#").unwrap();
    wait_for(&callee_rx, &mut callee_log, "DTMF recebido: #", 10);
    writeln!(stdin, "desligar").unwrap();
    wait_for(&caller_rx, &mut caller_log, "estado: DISCONNECTED", 10);
    writeln!(stdin, "sair").unwrap();
    drop(stdin);

    let caller_run = finish(caller, Duration::from_secs(15));
    let _ = callee.wait();

    assert_eq!(caller_run.code, Some(0), "stderr:\n{}", caller_run.stderr);
    assert!(
        !caller_run.stderr.contains("erro:"),
        "{}",
        caller_run.stderr
    );
    assert!(caller_log.contains("microfone silenciado"), "{caller_log}");
    assert!(caller_log.contains("microfone ativo"), "{caller_log}");
    // Dígitos chegam na ordem enviada.
    let digits: String = callee_log
        .lines()
        .filter_map(|l| l.split("DTMF recebido: ").nth(1))
        .collect();
    assert_eq!(digits, "123*#", "{callee_log}");
}
