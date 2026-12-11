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

/// Trava a execução em série e limpa o Asterisk (antes e depois): processos mortos pelo
/// teste deixam chamadas penduradas que contaminariam o teste seguinte.
struct Serial(#[allow(dead_code)] std::sync::MutexGuard<'static, ()>);

fn serial() -> Serial {
    let g = Serial(SERIAL.lock().unwrap_or_else(|e| e.into_inner()));
    reset_asterisk();
    g
}

impl Drop for Serial {
    fn drop(&mut self) {
        reset_asterisk();
    }
}

fn reset_asterisk() {
    let _ = Command::new("docker")
        .args([
            "exec",
            "alolinux-asterisk",
            "asterisk",
            "-rx",
            "channel request hangup all",
        ])
        .output();
    std::thread::sleep(Duration::from_millis(800));
}

/// Ajustes de um teste: servidor e linhas extras de `[account]`, `[network]` e `[dial]`.
#[derive(Default)]
struct Extra<'a> {
    server: Option<&'a str>,
    account: &'a str,
    network: &'a str,
    dial: &'a str,
}

fn config_file_ex(name: &str, codecs: &str, extra: &Extra) -> PathBuf {
    let server = extra.server.map(str::to_string).unwrap_or_else(|| {
        std::env::var("ALOLINUX_E2E_SERVER").unwrap_or_else(|_| "127.0.0.1".into())
    });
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
            "codecs = [{codecs_toml}]\n[account]\nserver = \"{server}\"\nusername = \"{name}\"\n{}\n\
             [network]\n{}\n[dial]\n{}\n",
            extra.account, extra.network, extra.dial
        ),
    )
    .unwrap();
    path
}

fn command(ext: &str, password: &str, codecs: &str, args: &[&str]) -> Command {
    command_ex(ext, password, codecs, &Extra::default(), args)
}

fn command_ex(ext: &str, password: &str, codecs: &str, extra: &Extra, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_alolinux"));
    c.arg("--config")
        .arg(config_file_ex(ext, codecs, extra))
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
    let _g = serial();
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

/// Número colado com formatação + prefixo de linha externa: o Asterisk recebe `0` + dígitos,
/// e o ramal (4 dígitos) segue sem prefixo.
#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn outside_prefix_and_cleanup_reach_the_server() {
    let _g = serial();
    reset_asterisk();
    let extra = Extra {
        dial: "outside_prefix = \"0\"\nextension_digits = 4",
        ..Extra::default()
    };
    for (typed, expected) in [
        ("(11) 3000-0000", "01130000000"),
        ("+55 11 3000-0000", "01130000000"),
        ("011999992222", "011999992222"),
        ("0800 123 4567", "008001234567"),
    ] {
        let mut child = command_ex(
            "1001",
            "teste1001",
            "PCMU",
            &extra,
            &["--call", typed, "--duration", "4"],
        )
        .spawn()
        .unwrap();
        let rx = lines_of(&mut child);
        let mut log = String::new();
        wait_for(&rx, &mut log, "estado: CONFIRMED", 20);
        let ch = channels("alolinux-asterisk");
        let _ = Proc(child);
        assert!(
            ch.lines().any(|l| l.contains(&format!("!{expected}!"))),
            "{typed:?} deveria chegar como {expected}; canais:\n{ch}\n{log}"
        );
        reset_asterisk();
    }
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
    let _g = serial();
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
    let _g = serial();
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
    let _g = serial();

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

// ---------------------------------------------------------------- Fase 5: várias chamadas

/// Mata o processo filho ao sair do escopo (inclusive se o teste falhar no meio).
struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Um processo da CLI com a saída lida por uma thread (`rx`) e um log acumulado.
struct Cli {
    _proc: Proc,
    rx: Receiver<String>,
    log: String,
    stdin: Option<std::process::ChildStdin>,
}

impl Cli {
    fn start(ext: &str, password: &str, args: &[&str]) -> Cli {
        let mut child = command(ext, password, "PCMU", args).spawn().unwrap();
        let rx = lines_of(&mut child);
        let stdin = child.stdin.take();
        Cli {
            _proc: Proc(child),
            rx,
            log: String::new(),
            stdin,
        }
    }

    fn say(&mut self, line: &str) {
        use std::io::Write;
        writeln!(self.stdin.as_mut().unwrap(), "{line}").unwrap();
    }

    fn wait(&mut self, needle: &str, secs: u64) {
        wait_for(&self.rx, &mut self.log, needle, secs);
    }

    /// Como `wait`, mas aceita uma linha que já tenha sido lida antes.
    fn wait_or_seen(&mut self, needle: &str, secs: u64) {
        if !self.log.contains(needle) {
            self.wait(needle, secs);
        }
    }

    /// Lê (sem esperar mais que `secs`) o que ainda chegar.
    fn drain(&mut self, secs: u64) {
        let end = Instant::now() + Duration::from_secs(secs);
        while let Ok(l) = self
            .rx
            .recv_timeout(end.saturating_duration_since(Instant::now()))
        {
            self.log.push_str(&l);
            self.log.push('\n');
        }
    }
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn dtmf_before_answer_completes_the_call() {
    let _g = serial();
    let mut caller = Cli::start("1001", "teste1001", &[]);
    caller.wait("registrado", 20);
    caller.say("ligar 602");
    caller.wait("estado: EARLY", 20);
    // A URA só atende depois de receber o '#'.
    std::thread::sleep(Duration::from_secs(2));
    caller.drain(0);
    assert!(!caller.log.contains("estado: CONFIRMED"), "{}", caller.log);
    caller.say("dtmf #");
    caller.wait("estado: CONFIRMED", 10);
    caller.say("desligar");
    caller.wait("estado: DISCONNECTED", 10);
}

fn channels(asterisk: &str) -> String {
    let out = Command::new("docker")
        .args([
            "exec",
            asterisk,
            "asterisk",
            "-rx",
            "core show channels concise",
        ])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn hold_and_resume() {
    let _g = serial();
    let mut callee = Cli::start("1002", "teste1002", &["--auto-answer", "--exit-after-call"]);
    callee.wait("registrado", 20);
    let mut me = Cli::start("1001", "teste1001", &[]);
    me.wait("registrado", 20);

    me.say("ligar 1002");
    me.wait("estado: CONFIRMED", 20);
    me.say("espera");
    me.wait("em espera (por nós)", 10);
    me.say("retomar");
    // "áudio ativo" aparece ao atender e de novo ao retomar
    me.wait("áudio ativo", 10);
    std::thread::sleep(Duration::from_secs(2));
    me.say("stats");
    me.wait("[stats]", 10);
    me.say("desligar");
    me.wait("estado: DISCONNECTED", 10);
    me.say("sair");

    let active = me.log.matches("áudio ativo").count();
    assert!(
        active >= 2,
        "esperava áudio ativo ao atender e ao retomar:\n{}",
        me.log
    );
    assert!(
        me.log.matches("em espera (por nós)").count() == 1,
        "{}",
        me.log
    );
    let (rx, tx) = stats(&me.log);
    assert!(
        rx > 20 && tx > 20,
        "rx={rx} tx={tx} depois de retomar\n{}",
        me.log
    );
    callee.wait("estado: DISCONNECTED", 10);
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn blind_transfer() {
    let _g = serial();
    // 1003 espera ser chamado; 1001 recebe a chamada do 1002 e a transfere para o 1003.
    let mut target = Cli::start("1003", "teste1003", &["--auto-answer", "--exit-after-call"]);
    target.wait("registrado", 20);
    let mut me = Cli::start("1001", "teste1001", &[]);
    me.wait("registrado", 20);
    let mut caller = Cli::start("1002", "teste1002", &["--call", "1001", "--duration", "10"]);

    me.wait("recebendo de", 20);
    me.say("atender");
    me.wait("estado: CONFIRMED", 20);
    // Espera o chamador também confirmar: transferir milissegundos depois de atender, com o
    // servidor ainda montando a ponte entre os dois, faz o Asterisk recusar o REFER (400/500).
    caller.wait("estado: CONFIRMED", 20);
    std::thread::sleep(Duration::from_millis(500));
    me.say("transferir 1003");
    me.wait("transferência:", 10);
    me.drain(2);
    // mostra o que o servidor respondeu, para o diagnóstico se o 1003 não for chamado
    println!("--- saída do 1001 após transferir:\n{}", me.log);
    target.wait("estado: CONFIRMED", 20);
    // depois da transferência confirmada, quem transferiu desliga a própria chamada
    me.wait_or_seen("estado: DISCONNECTED", 15);
    me.say("sair");

    assert!(
        me.log.contains("transferência: 200") || me.log.contains("transferência: 202"),
        "sem confirmação da transferência:\n{}",
        me.log
    );
    // o chamador original segue falando (agora com o 1003) até seu próprio desligamento
    caller.drain(15);
    assert!(
        caller.log.contains("estado: DISCONNECTED"),
        "o 1002 deveria encerrar normalmente:\n{}",
        caller.log
    );
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn attended_transfer() {
    let _g = serial();
    let mut a = Cli::start("1002", "teste1002", &["--auto-answer", "--exit-after-call"]);
    let mut b = Cli::start("1003", "teste1003", &["--auto-answer", "--exit-after-call"]);
    a.wait("registrado", 20);
    b.wait("registrado", 20);
    let mut me = Cli::start("1001", "teste1001", &[]);
    me.wait("registrado", 20);

    me.say("ligar 1002");
    me.wait("estado: CONFIRMED", 20);
    // com a chamada ativa, ligar outra coloca a primeira em espera
    me.say("ligar 1003");
    me.wait("em espera (por nós)", 10);
    b.wait("estado: CONFIRMED", 20);
    me.say("chamadas");
    me.wait("em espera:", 5);

    me.say("transferir-com");
    me.wait("transferência:", 10);
    // o servidor deve ter ligado 1002 e 1003 entre si
    std::thread::sleep(Duration::from_secs(3));
    let ch = channels("alolinux-asterisk");
    assert!(
        ch.contains("PJSIP/1002-") && ch.contains("PJSIP/1003-"),
        "esperava 1002 e 1003 ligados:\n{ch}\n{}",
        me.log
    );
    assert!(
        !ch.contains("PJSIP/1001-"),
        "o 1001 deveria ter saído da ligação:\n{ch}"
    );
    me.say("sair");
}

/// Apaga os recados. Só remover os arquivos não basta: o Asterisk guarda a contagem em memória
/// e continuaria avisando "1 nova", então reinicia o contêiner (poucos segundos).
fn clear_voicemail() {
    let _ = Command::new("docker")
        .args([
            "exec",
            "alolinux-asterisk",
            "sh",
            "-c",
            "rm -f /var/spool/asterisk/voicemail/default/1001/INBOX/*",
        ])
        .output();
    restart_asterisk();
}

fn restart_asterisk() {
    let _ = Command::new("docker")
        .args(["restart", "-t", "2", "alolinux-asterisk"])
        .output();
    let _ = Command::new("docker")
        .args([
            "exec",
            "alolinux-asterisk",
            "asterisk",
            "-rx",
            "core waitfullybooted",
        ])
        .output();
    std::thread::sleep(Duration::from_secs(2));
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn blf_follows_extension_state() {
    let _g = serial();
    let mut me = Cli::start("1001", "teste1001", &["--watch", "1002"]);
    me.wait("registrado", 20);
    let mut callee = Cli::start("1002", "teste1002", &["--auto-answer", "--exit-after-call"]);
    callee.wait("registrado", 20);
    me.wait("[blf] 1002: livre", 15);

    let mut caller = Cli::start(
        "1003",
        "teste1003",
        &["--call", "1002", "--duration", "3", "--exit-after-call"],
    );
    me.wait("[blf] 1002: em chamada", 20);
    me.wait("[blf] 1002: livre", 20);
    caller.wait("estado: DISCONNECTED", 10);
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn voicemail_indicator_arrives() {
    let _g = serial();
    clear_voicemail();
    let mut me = Cli::start("1001", "teste1001", &[]);
    me.wait("registrado", 20);
    let mut caller = Cli::start("1003", "teste1003", &[]);
    caller.wait("registrado", 20);
    caller.say("ligar 700");
    caller.wait("estado: CONFIRMED", 20);
    // O Asterisk toca o aviso ("a pessoa no ramal... não está disponível") e o bipe antes de
    // gravar; desligar antes disso não deixa recado.
    std::thread::sleep(Duration::from_secs(14));
    caller.say("desligar");
    caller.wait("estado: DISCONNECTED", 10);
    me.wait("[caixa postal] 1 nova(s)", 20);
    caller.say("sair");
    me.say("sair");
    clear_voicemail();
}

// ---------------------------------------------------------------- Fase 6: TCP e TLS

/// CA de teste gerada por `docker/gen-certs.sh` (as chaves ficam fora do git).
fn test_ca() -> String {
    let p = format!("{}/../../docker/certs/ca.crt", env!("CARGO_MANIFEST_DIR"));
    assert!(
        std::path::Path::new(&p).is_file(),
        "faltam os certificados de teste: rode docker/gen-certs.sh e recrie o contêiner"
    );
    p
}

fn echo_call(extra: &Extra) -> Run {
    let child = command_ex(
        "1001",
        "teste1001",
        "G722,PCMA,PCMU",
        extra,
        &["--call", "600", "--duration", "3"],
    )
    .spawn()
    .unwrap();
    finish(child, Duration::from_secs(40))
}

fn assert_echo_ok(r: &Run) {
    assert_eq!(
        r.code,
        Some(0),
        "stdout:\n{}\nstderr:\n{}",
        r.stdout,
        r.stderr
    );
    assert!(r.stdout.contains("estado: CONFIRMED"), "{}", r.stdout);
    let (rx, tx) = stats(&r.stdout);
    assert!(rx > 20 && tx > 20, "rx={rx} tx={tx}\n{}", r.stdout);
}

fn assert_registration_refused(r: &Run) {
    assert_eq!(
        r.code,
        Some(2),
        "stdout:\n{}\nstderr:\n{}",
        r.stdout,
        r.stderr
    );
    assert!(r.stderr.contains("falha no registro"), "{}", r.stderr);
    assert!(!r.stdout.contains("CONFIRMED"), "{}", r.stdout);
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn tcp_registers_and_calls() {
    let _g = serial();
    assert_echo_ok(&echo_call(&Extra {
        account: "transport = \"tcp\"",
        ..Default::default()
    }));
}

#[test]
#[ignore = "requer o Asterisk de teste e docker/gen-certs.sh"]
fn tls_with_trusted_ca_registers_and_calls() {
    let _g = serial();
    let net = format!("tls_ca_file = \"{}\"", test_ca());
    // sem porta: o TLS deve usar a 5061 sozinho
    assert_echo_ok(&echo_call(&Extra {
        server: Some("127.0.0.1"),
        account: "transport = \"tls\"",
        network: &net,
        ..Default::default()
    }));
}

#[test]
#[ignore = "requer o Asterisk de teste e docker/gen-certs.sh"]
fn tls_rejects_untrusted_certificate() {
    let _g = serial();
    // sem a CA de teste, o pacote de CAs do sistema não reconhece o certificado
    assert_registration_refused(&echo_call(&Extra {
        server: Some("127.0.0.1"),
        account: "transport = \"tls\"",
        ..Default::default()
    }));
}

#[test]
#[ignore = "requer o Asterisk de teste e docker/gen-certs.sh"]
fn tls_rejects_certificate_for_another_name() {
    let _g = serial();
    // a CA é a certa, mas o certificado da 5062 é de outro nome (pbx.exemplo.test)
    let net = format!("tls_ca_file = \"{}\"", test_ca());
    assert_registration_refused(&echo_call(&Extra {
        server: Some("127.0.0.1:5062"),
        account: "transport = \"tls\"",
        network: &net,
        ..Default::default()
    }));
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn tls_verification_can_be_turned_off() {
    let _g = serial();
    assert_echo_ok(&echo_call(&Extra {
        server: Some("127.0.0.1"),
        account: "transport = \"tls\"",
        network: "tls_verify = false",
        ..Default::default()
    }));
}

// ---------------------------------------------------------------- Fase 6: SRTP

/// `[stats]` da chamada, em texto (para conferir `srtp=`).
fn stats_line(out: &str) -> String {
    out.lines()
        .find(|l| l.starts_with("[stats]"))
        .unwrap_or_else(|| panic!("sem linha [stats]:\n{out}"))
        .to_string()
}

/// `ext` liga para `dest` por TLS com o modo SRTP dado (`off`, `optional`, `required`).
fn srtp_call(ext: &str, password: &str, srtp: &str, dest: &str) -> Run {
    let net = format!("tls_ca_file = \"{}\"", test_ca());
    let account = format!("transport = \"tls\"\nsrtp = \"{srtp}\"");
    let child = command_ex(
        ext,
        password,
        "PCMU",
        &Extra {
            server: Some("127.0.0.1"),
            account: &account,
            network: &net,
            ..Default::default()
        },
        &["--call", dest, "--duration", "3"],
    )
    .spawn()
    .unwrap();
    finish(child, Duration::from_secs(40))
}

#[test]
#[ignore = "requer o Asterisk de teste e docker/gen-certs.sh"]
fn srtp_required_call_is_encrypted() {
    let _g = serial();
    let r = srtp_call("1101", "teste1101", "required", "600");
    assert_echo_ok(&r);
    let st = stats_line(&r.stdout);
    // a cifra tem que aparecer: provamos que o SRTP está ATIVO, não só pedido
    assert!(st.contains("srtp=AES_CM_128_HMAC_SHA1"), "{st}");
}

#[test]
#[ignore = "requer o Asterisk de teste e docker/gen-certs.sh"]
fn srtp_between_two_encrypted_extensions() {
    let _g = serial();
    let net = format!("tls_ca_file = \"{}\"", test_ca());
    let account = "transport = \"tls\"\nsrtp = \"required\"";
    let extra = Extra {
        server: Some("127.0.0.1"),
        account,
        network: &net,
        ..Default::default()
    };
    let mut callee = command_ex(
        "1102",
        "teste1102",
        "PCMU",
        &extra,
        &["--auto-answer", "--exit-after-call"],
    )
    .spawn()
    .unwrap();
    let lines = lines_of(&mut callee);
    let mut log = String::new();
    wait_for(&lines, &mut log, "registrado", 20);
    let caller = command_ex(
        "1101",
        "teste1101",
        "PCMU",
        &extra,
        &["--call", "1102", "--duration", "3"],
    )
    .spawn()
    .unwrap();
    let r = finish(caller, Duration::from_secs(40));
    // com limite de tempo: se a chamada nunca acontecer, o chamado não sai sozinho
    let _ = finish(callee, Duration::from_secs(15));
    assert_echo_ok(&r);
    assert!(
        stats_line(&r.stdout).contains("srtp=AES_CM_128"),
        "{}",
        r.stdout
    );
}

#[test]
#[ignore = "requer o Asterisk de teste e docker/gen-certs.sh"]
fn srtp_required_refuses_a_server_without_srtp() {
    let _g = serial();
    // 1001 não tem SRTP no servidor: o Asterisk atende com áudio aberto e o softphone
    // deve derrubar a chamada em vez de falar sem criptografia.
    let r = srtp_call("1001", "teste1001", "required", "600");
    assert!(!r.stdout.contains("estado: CONFIRMED"), "{}", r.stdout);
    assert!(
        !r.stdout.contains("[stats]") || !stats_line(&r.stdout).contains("rx_pkts=0"),
        "{}",
        r.stdout
    );
    assert!(r.stdout.contains("DISCONNECTED"), "{}", r.stdout);
}

#[test]
#[ignore = "requer o Asterisk de teste e docker/gen-certs.sh"]
fn srtp_optional_falls_back_to_plain_and_says_so() {
    let _g = serial();
    let r = srtp_call("1001", "teste1001", "optional", "600");
    assert_echo_ok(&r);
    // o servidor não tem SRTP: a chamada segue aberta e o [stats] não finge o contrário
    assert!(stats_line(&r.stdout).contains("srtp=não"), "{}", r.stdout);
}

// ---------------------------------------------------------------- Fase 6: reconexão

/// Religa o Asterisk de teste ao sair (inclusive se o teste falhar no meio), senão os
/// testes seguintes ficariam sem servidor.
struct StartAsterisk;

impl Drop for StartAsterisk {
    fn drop(&mut self) {
        let _ = Command::new("docker")
            .args(["start", "alolinux-asterisk"])
            .output();
        let _ = Command::new("docker")
            .args([
                "exec",
                "alolinux-asterisk",
                "asterisk",
                "-rx",
                "core waitfullybooted",
            ])
            .output();
        std::thread::sleep(Duration::from_secs(2));
    }
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up); para e religa o servidor"]
fn reconnects_by_itself_after_the_server_restarts_over_tcp() {
    let _g = serial();
    let _restart = StartAsterisk;
    let mut child = command_ex(
        "1001",
        "teste1001",
        "PCMU",
        &Extra {
            account: "transport = \"tcp\"",
            ..Default::default()
        },
        &[],
    )
    .spawn()
    .unwrap();
    let rx = lines_of(&mut child);
    let proc = Proc(child);
    let mut log = String::new();
    wait_for(&rx, &mut log, "registrado (200", 20);

    // o servidor some: o softphone tem que perceber e avisar que vai tentar de novo
    let _ = Command::new("docker")
        .args(["stop", "-t", "1", "alolinux-asterisk"])
        .output();
    wait_for(&rx, &mut log, "NÃO registrado", 20);
    wait_for(&rx, &mut log, "reconectando", 10);

    // o servidor volta: sem ninguém mexer, ele registra sozinho
    let _ = Command::new("docker")
        .args(["start", "alolinux-asterisk"])
        .output();
    wait_for(&rx, &mut log, "registrado (200", 60);
    drop(proc);
}

// ------------------------------------------------------- Fase 6: STUN, ICE, NAT

/// STUN mínimo (RFC 5389) em UDP local: responde a cada Binding Request com o endereço de
/// onde ela veio e conta quantas recebeu.
struct FakeStun {
    addr: String,
    requests: std::sync::Arc<std::sync::atomic::AtomicU32>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl FakeStun {
    fn start() -> FakeStun {
        use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
        use std::sync::Arc;
        let sock = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        sock.set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let addr = sock.local_addr().unwrap().to_string();
        let requests = Arc::new(AtomicU32::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (r, s) = (requests.clone(), stop.clone());
        std::thread::spawn(move || {
            let mut buf = [0u8; 1500];
            while !s.load(Ordering::Relaxed) {
                let Ok((n, from)) = sock.recv_from(&mut buf) else {
                    continue;
                };
                // cabeçalho STUN: tipo 0x0001 (Binding Request), 20 bytes, cookie 0x2112A442
                if n < 20 || buf[0..2] != [0, 1] || buf[4..8] != [0x21, 0x12, 0xA4, 0x42] {
                    continue;
                }
                r.fetch_add(1, Ordering::Relaxed);
                let std::net::SocketAddr::V4(v4) = from else {
                    continue;
                };
                let port = v4.port() ^ 0x2112;
                let ip = u32::from(*v4.ip()) ^ 0x2112_A442;
                let mut resp = vec![0x01, 0x01, 0, 12];
                resp.extend_from_slice(&buf[4..20]); // cookie + id da transação
                resp.extend_from_slice(&[0x00, 0x20, 0, 8, 0, 1]); // XOR-MAPPED-ADDRESS, IPv4
                resp.extend_from_slice(&port.to_be_bytes());
                resp.extend_from_slice(&ip.to_be_bytes());
                let _ = sock.send_to(&resp, from);
            }
        });
        FakeStun {
            addr,
            requests,
            stop,
        }
    }

    fn requests(&self) -> u32 {
        self.requests.load(std::sync::atomic::Ordering::Relaxed)
    }
}

impl Drop for FakeStun {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn stun_is_queried_and_call_still_works() {
    let _g = serial();
    let stun = FakeStun::start();
    let net = format!("stun_server = \"{}\"", stun.addr);
    assert_echo_ok(&echo_call(&Extra {
        network: &net,
        ..Default::default()
    }));
    assert!(stun.requests() > 0, "o pjsua nunca consultou o STUN");
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn dead_stun_server_does_not_block_registration() {
    let _g = serial();
    // porta 9 (discard) sem ninguém: ninguém responde
    assert_echo_ok(&echo_call(&Extra {
        network: "stun_server = \"127.0.0.1:9\"",
        ..Default::default()
    }));
}

#[test]
#[ignore = "requer o Asterisk de teste (docker compose up)"]
fn ice_call_has_rtp_both_ways() {
    let _g = serial();
    let stun = FakeStun::start();
    let net = format!("stun_server = \"{}\"\nice = true", stun.addr);
    assert_echo_ok(&echo_call(&Extra {
        network: &net,
        ..Default::default()
    }));
}
