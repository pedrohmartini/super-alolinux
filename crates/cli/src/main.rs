//! CLI do Super AloLinux: registra um ramal e permite ligar/atender pelo terminal.

use alolinux_core::config::{self, Config, EchoCanceller};
use alolinux_core::{Session, SessionOptions};
use clap::{Args, Parser, Subcommand, ValueEnum};
use pjsua::{CallId, CallState, Endpoint, EndpointConfig, Event, MediaStatus};
use std::io::BufRead;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::mpsc::{channel, Sender};
use std::time::Duration;

#[derive(Parser)]
#[command(name = "alolinux", version, about = "Softphone SIP para FreePBX")]
struct Cli {
    /// Arquivo de configuração (padrão: ~/.config/super-alolinux/config.toml)
    #[arg(short, long, global = true)]
    config: Option<PathBuf>,
    /// Mais detalhes dos logs do PJSIP (-v, -vv, -vvv)
    #[arg(short, long, action = clap::ArgAction::Count, global = true)]
    verbose: u8,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Registra o ramal e abre o console interativo
    Run(RunArgs),
    /// Lista os dispositivos de áudio (ALSA) disponíveis
    Devices,
    /// Imprime um arquivo de configuração de exemplo
    ConfigExample,
}

#[derive(Args)]
struct RunArgs {
    /// Atende automaticamente as chamadas recebidas
    #[arg(long)]
    auto_answer: bool,
    /// Disca para este destino assim que registrar (modo em lote)
    #[arg(long, value_name = "DESTINO")]
    call: Option<String>,
    /// Com --call: desliga depois de N segundos de conversa
    #[arg(long, value_name = "SEGUNDOS", default_value_t = 5)]
    duration: u64,
    /// Monitora o estado (BLF) deste ramal; pode repetir a opção
    #[arg(long, value_name = "RAMAL")]
    watch: Vec<String>,
    /// Encerra o programa quando a chamada terminar
    #[arg(long)]
    exit_after_call: bool,
    /// Sem placa de som (para testes)
    #[arg(long)]
    null_audio: bool,
    /// Sobrescreve o cancelador de eco do config.toml (para comparar)
    #[arg(long, value_enum, value_name = "ALGORITMO")]
    echo_canceller: Option<EcArg>,
    /// Liga/desliga a supressão de ruído, sobrescrevendo o config.toml
    #[arg(long, value_enum, value_name = "on|off")]
    noise_suppression: Option<OnOff>,
}

#[derive(Clone, Copy, ValueEnum)]
enum EcArg {
    Off,
    Speex,
    Webrtc,
    Webrtc3,
}

#[derive(Clone, Copy, ValueEnum)]
enum OnOff {
    On,
    Off,
}

impl From<EcArg> for EchoCanceller {
    fn from(a: EcArg) -> Self {
        match a {
            EcArg::Off => EchoCanceller::Off,
            EcArg::Speex => EchoCanceller::Speex,
            EcArg::Webrtc => EchoCanceller::Webrtc,
            EcArg::Webrtc3 => EchoCanceller::Webrtc3,
        }
    }
}

fn log_level(verbose: u8) -> u32 {
    1 + verbose.min(4) as u32
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match &cli.command {
        Command::ConfigExample => {
            print!("{}", config::EXAMPLE);
            ExitCode::SUCCESS
        }
        Command::Devices => devices(&cli),
        Command::Run(args) => run(&cli, args),
    }
}

fn devices(cli: &Cli) -> ExitCode {
    let cfg = EndpointConfig {
        log_level: log_level(cli.verbose),
        ..Default::default()
    };
    let (ep, _rx) = match Endpoint::new(cfg) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("erro: {e}");
            return ExitCode::from(2);
        }
    };
    match ep.audio_devices() {
        Ok(list) => {
            println!(
                "{:>3}  {:<8} {:<3} {:<3}  NOME",
                "ID", "DRIVER", "IN", "OUT"
            );
            for d in list {
                println!(
                    "{:>3}  {:<8} {:<3} {:<3}  {}",
                    d.id, d.driver, d.inputs, d.outputs, d.name
                );
                if let Some(desc) = &d.description {
                    println!("{:>22}({desc})", "");
                }
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("erro: {e}");
            ExitCode::from(2)
        }
    }
}

enum Msg {
    Event(Event),
    Line(String),
    Eof,
    HangupTimer(CallId),
    RegistrationTimeout,
}

const HELP: &str = "\
comandos:
  ligar <destino>     disca (com chamada ativa, a atual vai para espera) [call]
  atender             atende a chamada recebida                      [answer]
  recusar             recusa a chamada recebida                      [reject]
  desligar            encerra a chamada atual                        [hangup]
  monitorar <ramal>   mostra o estado (livre/tocando/em chamada) do ramal  [watch]
  espera / retomar    coloca a chamada atual em espera / a retoma    [hold/resume]
  trocar              alterna entre a chamada atual e a em espera    [swap]
  transferir <dest>   transferência cega da chamada atual            [xfer]
  transferir-com      transferência assistida: a chamada em espera passa a falar
                      com a chamada atual (de consulta)              [attxfer]
  chamadas            lista as chamadas                              [calls]
  dtmf <dígitos>      envia tons DTMF (0-9 * # A-D)
  mudo / voz          silencia / reativa o microfone                 [mute/unmute]
  stats               estatísticas RTP da chamada atual
  dispositivos        lista dispositivos de áudio                    [devices]
  ajuda               esta lista                                     [help]
  sair                encerra                                        [quit]";

fn run(cli: &Cli, args: &RunArgs) -> ExitCode {
    let path = match cli.config.clone().or_else(config::default_path) {
        Some(p) => p,
        None => {
            eprintln!("erro: não foi possível determinar o caminho da configuração; use --config");
            return ExitCode::from(2);
        }
    };
    let cfg = match Config::load(&path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("erro: {e}");
            eprintln!(
                "dica: gere um modelo com `alolinux config-example > {}`",
                path.display()
            );
            return ExitCode::from(2);
        }
    };
    if let Some(w) = config::permission_warning(&path, &cfg) {
        eprintln!("aviso: {w}");
    }

    let opts = SessionOptions {
        log_level: log_level(cli.verbose),
        null_audio: args.null_audio,
        echo_canceller: args.echo_canceller.map(Into::into),
        noise_suppression: args.noise_suppression.map(|v| matches!(v, OnOff::On)),
        event_log: None,
    };
    let (session, events) = match Session::start(cfg, opts) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("erro: {e}");
            return ExitCode::from(2);
        }
    };

    let batch = args.call.is_some() || args.exit_after_call;
    let (tx, rx) = channel::<Msg>();
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for ev in events {
                if tx.send(Msg::Event(ev)).is_err() {
                    break;
                }
            }
        });
    }
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                match line {
                    Ok(l) => {
                        if tx.send(Msg::Line(l)).is_err() {
                            return;
                        }
                    }
                    Err(_) => break,
                }
            }
            let _ = tx.send(Msg::Eof);
        });
    }
    if batch {
        let tx = tx.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(15));
            let _ = tx.send(Msg::RegistrationTimeout);
        });
    } else {
        println!("Registrando... (digite `ajuda` para ver os comandos)");
    }

    let mut st = State::default();
    while let Ok(msg) = rx.recv() {
        match msg {
            Msg::Event(ev) => {
                if let Some(code) = handle_event(&session, args, &tx, &mut st, ev) {
                    return code;
                }
            }
            Msg::Line(l) => {
                if handle_line(&session, &mut st, l.trim()) {
                    return ExitCode::SUCCESS;
                }
            }
            Msg::Eof => {
                if !batch {
                    return ExitCode::SUCCESS;
                }
            }
            Msg::HangupTimer(id) => {
                if st.current == Some(id) {
                    print_stats(&session, id);
                    if let Err(e) = session.hangup(id) {
                        eprintln!("erro: {e}");
                    }
                }
            }
            Msg::RegistrationTimeout => {
                if !st.registered && !st.ever_registered {
                    eprintln!("erro: tempo esgotado esperando o registro no servidor");
                    return ExitCode::from(2);
                }
            }
        }
    }
    ExitCode::SUCCESS
}

#[derive(Default)]
struct State {
    registered: bool,
    ever_registered: bool,
    current: Option<CallId>,
    /// Chamada em espera (por nós) enquanto falamos com outra.
    held: Option<CallId>,
    incoming: Option<CallId>,
    confirmed_once: bool,
    muted: bool,
    call_placed: bool,
    watch_started: bool,
}

fn print_stats(session: &Session, call: CallId) {
    match session.stats(call) {
        Some(s) => println!(
            "[stats] chamada={call} rx_pkts={} tx_pkts={} rx_perdidos={} tx_perdidos={} rtt={} jitter_rx={:.1}ms jitter_tx={:.1}ms codec={} srtp={}",
            s.rx_packets,
            s.tx_packets,
            s.rx_lost,
            s.tx_lost,
            s.rtt_ms.map_or("?".to_string(), |r| format!("{r:.1}ms")),
            s.rx_jitter_ms,
            s.tx_jitter_ms,
            s.codec.as_deref().unwrap_or("?"),
            s.srtp.as_deref().unwrap_or("não")
        ),
        None => println!("[stats] chamada={call} indisponível"),
    }
}

/// Retorna `Some(código)` quando o programa deve encerrar.
fn handle_event(
    session: &Session,
    args: &RunArgs,
    tx: &Sender<Msg>,
    st: &mut State,
    ev: Event,
) -> Option<ExitCode> {
    let batch = args.call.is_some() || args.exit_after_call;
    let hang_up_after_transfer = alolinux_core::transfer_completed(&ev);
    match ev {
        Event::Registration {
            code,
            reason,
            registered,
            ..
        } => {
            st.registered = registered;
            if registered {
                st.ever_registered = true;
                println!("[registro] registrado ({code} {reason})");
                if !st.watch_started {
                    st.watch_started = true;
                    for n in &args.watch {
                        match session.watch(n) {
                            Ok(_) => println!("[blf] monitorando {n}"),
                            Err(e) => eprintln!("erro: {e}"),
                        }
                    }
                }
                if let (Some(target), false) = (&args.call, st.call_placed) {
                    st.call_placed = true;
                    match session.call(target) {
                        Ok(id) => {
                            st.current = Some(id);
                            println!("[chamada {id}] discando {target}");
                        }
                        Err(e) => {
                            eprintln!("erro: {e}");
                            return Some(ExitCode::from(1));
                        }
                    }
                }
            } else {
                println!("[registro] NÃO registrado ({code} {reason})");
                if batch && !st.ever_registered {
                    eprintln!("erro: falha no registro ({code} {reason})");
                    return Some(ExitCode::from(2));
                }
            }
        }
        Event::Reconnecting {
            attempt,
            in_secs,
            cause,
        } => {
            use alolinux_core::ReconnectCause as C;
            let why = match cause {
                C::RegistrationLost => "registro perdido",
                C::NetworkChanged => "a rede mudou",
                C::Resumed => "voltou da suspensão",
            };
            println!("[registro] reconectando ({why}; tentativa {attempt} em {in_secs} s)");
        }
        Event::IncomingCall { call_id, from, .. } => {
            if st.current.is_some() {
                // Outra chamada em andamento: não a substitui; o usuário decide.
                println!("[chamada {call_id}] recebendo de {from} (há outra chamada em andamento)");
                println!(
                    "            `atender` coloca a atual em espera; `recusar` mantém a atual"
                );
                st.incoming = Some(call_id);
                return None;
            }
            println!("[chamada {call_id}] recebendo de {from}");
            st.current = Some(call_id);
            if args.auto_answer {
                match session.answer(call_id) {
                    Ok(()) => println!("[chamada {call_id}] atendida automaticamente"),
                    Err(e) => eprintln!("erro: {e}"),
                }
            } else {
                st.incoming = Some(call_id);
                println!("            digite `atender` ou `recusar`");
            }
        }
        Event::CallState {
            call_id,
            state,
            status_code,
            reason,
        } => {
            if status_code == 0 {
                println!("[chamada {call_id}] estado: {state}");
            } else {
                println!("[chamada {call_id}] estado: {state} ({status_code} {reason})");
            }
            match state {
                CallState::Confirmed => {
                    st.confirmed_once = true;
                    st.incoming = None;
                    if args.call.is_some() {
                        let tx = tx.clone();
                        let secs = args.duration;
                        std::thread::spawn(move || {
                            std::thread::sleep(Duration::from_secs(secs));
                            let _ = tx.send(Msg::HangupTimer(call_id));
                        });
                    }
                }
                CallState::Disconnected => {
                    if st.current == Some(call_id) {
                        st.current = st.held.take();
                        if let Some(h) = st.current {
                            println!("[chamada {h}] é a chamada atual (em espera: `retomar`)");
                        }
                    } else if st.held == Some(call_id) {
                        st.held = None;
                    }
                    if st.incoming == Some(call_id) {
                        st.incoming = None;
                    }
                    if batch {
                        return Some(if st.confirmed_once {
                            ExitCode::SUCCESS
                        } else {
                            ExitCode::from(1)
                        });
                    }
                }
                _ => {}
            }
        }
        Event::MediaState { call_id, status } => match status {
            MediaStatus::Active => println!("[chamada {call_id}] áudio ativo"),
            MediaStatus::LocalHold => println!("[chamada {call_id}] em espera (por nós)"),
            MediaStatus::RemoteHold => println!("[chamada {call_id}] em espera (pelo outro lado)"),
            MediaStatus::Error => println!("[chamada {call_id}] erro de áudio"),
            MediaStatus::None => {}
        },
        Event::TransferStatus {
            call_id,
            code,
            text,
            finished,
        } => {
            println!(
                "[chamada {call_id}] transferência: {code} {text}{}",
                if finished { " (final)" } else { "" }
            );
            if let Some(id) = hang_up_after_transfer {
                let _ = session.hangup(id);
            }
        }
        Event::Dtmf { call_id, digit } => println!("[chamada {call_id}] DTMF recebido: {digit}"),
        Event::Buddy { uri, state, .. } => {
            let text = match state {
                alolinux_core::BuddyState::Unknown => "desconhecido",
                alolinux_core::BuddyState::Idle => "livre",
                alolinux_core::BuddyState::Ringing => "tocando",
                alolinux_core::BuddyState::Busy => "em chamada",
            };
            println!("[blf] {}: {text}", alolinux_core::peer_number(&uri));
        }
        Event::Mwi { summary, .. } => println!(
            "[caixa postal] {} nova(s), {} antiga(s){}",
            summary.new,
            summary.old,
            if summary.waiting {
                " (há recados)"
            } else {
                ""
            }
        ),
    }
    None
}

/// Retorna `true` para encerrar.
fn handle_line(session: &Session, st: &mut State, line: &str) -> bool {
    let (cmd, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let rest = rest.trim();
    let need_call = |st: &State| -> Option<CallId> {
        if st.current.is_none() {
            println!("nenhuma chamada ativa");
        }
        st.current
    };
    let report = |r: Result<(), alolinux_core::SessionError>| {
        if let Err(e) = r {
            eprintln!("erro: {e}");
        }
    };
    match cmd {
        "" => {}
        "ligar" | "call" => {
            if rest.is_empty() {
                println!("uso: ligar <destino>");
            } else if st.held.is_some() {
                println!("já há uma chamada em espera; encerre ou retome uma delas antes");
            } else {
                // Com uma chamada ativa, ela vai para espera (como em qualquer telefone).
                let previous = st.current;
                if let Some(cur) = previous {
                    report(session.hold(cur));
                }
                match session.call(rest) {
                    Ok(id) => {
                        st.held = previous;
                        st.current = Some(id);
                        println!("[chamada {id}] discando {rest}");
                    }
                    Err(e) => {
                        eprintln!("erro: {e}");
                        if let Some(cur) = previous {
                            report(session.resume(cur));
                        }
                    }
                }
            }
        }
        "atender" | "answer" => match st.incoming {
            Some(id) => {
                if let Some(cur) = st.current.filter(|c| *c != id) {
                    report(session.hold(cur));
                    st.held = Some(cur);
                }
                st.current = Some(id);
                report(session.answer(id));
            }
            None => println!("nenhuma chamada recebida aguardando"),
        },
        "recusar" | "reject" => match st.incoming {
            Some(id) => {
                if st.current == Some(id) {
                    st.current = None;
                }
                report(session.reject(id));
            }
            None => println!("nenhuma chamada recebida aguardando"),
        },
        "monitorar" | "watch" => {
            if rest.is_empty() {
                println!("uso: monitorar <ramal>");
            } else {
                match session.watch(rest) {
                    Ok(_) => println!("[blf] monitorando {rest}"),
                    Err(e) => eprintln!("erro: {e}"),
                }
            }
        }
        "espera" | "hold" => {
            if let Some(id) = need_call(st) {
                report(session.hold(id));
            }
        }
        "retomar" | "resume" => {
            if let Some(id) = need_call(st) {
                report(session.resume(id));
            }
        }
        "trocar" | "swap" => match (st.current, st.held) {
            (Some(cur), Some(held)) => {
                report(session.hold(cur));
                report(session.resume(held));
                st.current = Some(held);
                st.held = Some(cur);
            }
            _ => println!("é preciso ter uma chamada atual e outra em espera"),
        },
        "transferir" | "xfer" => {
            if rest.is_empty() {
                println!("uso: transferir <destino>");
            } else if let Some(id) = need_call(st) {
                report(session.transfer(id, rest));
            }
        }
        "transferir-com" | "attxfer" => match (st.held, st.current) {
            (Some(held), Some(cur)) => report(session.transfer_attended(held, cur)),
            _ => println!(
                "é preciso ter uma chamada em espera (a transferir) e uma atual (de consulta)"
            ),
        },
        "chamadas" | "calls" => {
            match (st.current, st.held, st.incoming) {
                (None, None, None) => println!("nenhuma chamada"),
                (cur, held, inc) => {
                    if let Some(id) = cur {
                        println!("  atual:      chamada {id}");
                    }
                    if let Some(id) = held {
                        println!("  em espera:  chamada {id}");
                    }
                    if let Some(id) = inc.filter(|i| Some(*i) != cur) {
                        println!("  tocando:    chamada {id}");
                    }
                }
            };
        }
        "desligar" | "hangup" => {
            if let Some(id) = need_call(st) {
                report(session.hangup(id));
            }
        }
        "dtmf" => {
            if let Some(id) = need_call(st) {
                report(session.send_dtmf(id, rest));
            }
        }
        "mudo" | "mute" => {
            st.muted = true;
            report(session.set_muted(true));
            println!("microfone silenciado");
        }
        "voz" | "unmute" => {
            st.muted = false;
            report(session.set_muted(false));
            println!("microfone ativo");
        }
        "stats" => {
            if let Some(id) = need_call(st) {
                print_stats(session, id);
            }
        }
        "dispositivos" | "devices" => match session.audio_devices() {
            Ok(list) => {
                for d in list {
                    println!(
                        "{:>3}  {:<6} in={} out={}  {}",
                        d.id, d.driver, d.inputs, d.outputs, d.name
                    );
                }
            }
            Err(e) => eprintln!("erro: {e}"),
        },
        "ajuda" | "help" | "?" => println!("{HELP}"),
        "sair" | "quit" | "exit" => return true,
        other => println!("comando desconhecido: {other} (digite `ajuda`)"),
    }
    false
}
