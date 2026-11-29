//! Thread dona da `Session`: a interface envia comandos e recebe eventos, sem nunca bloquear
//! (discar pode resolver DNS; o pjsua pode demorar para responder).

use crate::config::Config;
use crate::session::{Session, SessionOptions};
use pjsua::{AudioDevice, CallId, CallState, Event};
use std::collections::HashSet;
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Call(String),
    Answer(CallId),
    Reject(CallId),
    /// Responde 486 (ocupado) a uma chamada que chega durante outra.
    Busy(CallId),
    Hangup(CallId),
    Hold(CallId),
    Resume(CallId),
    /// Transferência cega para um ramal/número/URI.
    Transfer(CallId, String),
    /// Transferência assistida: (chamada transferida, chamada de consulta).
    TransferAttended(CallId, CallId),
    Dtmf(CallId, String),
    SetMuted(bool),
    /// Passa a monitorar o estado (BLF) destes ramais, no lugar dos que já eram monitorados.
    Watch(Vec<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum BackendEvent {
    /// Sessão SIP iniciada (o registro no servidor chega depois, como `Sip(Registration)`).
    Started,
    /// Dispositivos de áudio disponíveis (enviado logo após `Started`).
    AudioDevices(Vec<AudioDevice>),
    StartFailed(String),
    Sip(Event),
    /// O discado foi aceito pelo PJSIP.
    CallPlaced {
        call_id: CallId,
        target: String,
    },
    /// Estatísticas de áudio de uma chamada em andamento (a cada
    /// [`quality::SAMPLE_INTERVAL_SECS`](crate::quality::SAMPLE_INTERVAL_SECS) segundos).
    Stats {
        call_id: CallId,
        stats: pjsua::CallStats,
    },
    /// Falha de um comando (mensagem pronta para o usuário).
    Error(String),
}

enum Msg {
    Cmd(Command),
    Ev(Event),
    Shutdown,
}

pub struct Backend {
    tx: Sender<Msg>,
    join: Option<JoinHandle<()>>,
}

impl Backend {
    /// Inicia a sessão em uma thread própria. `on_event` roda nessa thread (ou na do PJSIP
    /// encaminhada): deve apenas repassar o evento (ex.: para um canal da interface).
    pub fn spawn(
        config: Config,
        opts: SessionOptions,
        on_event: impl Fn(BackendEvent) + Send + 'static,
    ) -> Backend {
        let (tx, rx) = channel::<Msg>();
        let tx_worker = tx.clone();
        let join = std::thread::Builder::new()
            .name("alolinux-backend".into())
            .spawn(move || {
                let (session, events) = match Session::start(config, opts) {
                    Ok(v) => v,
                    Err(e) => {
                        on_event(BackendEvent::StartFailed(e.to_string()));
                        return;
                    }
                };
                // Encaminha os eventos do PJSIP para a mesma fila dos comandos.
                std::thread::spawn(move || {
                    for ev in events {
                        if tx_worker.send(Msg::Ev(ev)).is_err() {
                            break;
                        }
                    }
                });
                on_event(BackendEvent::Started);
                if let Ok(devices) = session.audio_devices() {
                    on_event(BackendEvent::AudioDevices(devices));
                }
                let mut watched: Vec<(String, pjsua::BuddyId)> = Vec::new();
                // Chamadas com conversa em andamento, para medir a qualidade do áudio.
                let mut talking: HashSet<CallId> = HashSet::new();
                let interval = Duration::from_secs(crate::quality::SAMPLE_INTERVAL_SECS);
                let mut next_sample = Instant::now() + interval;
                loop {
                    let msg = match rx
                        .recv_timeout(next_sample.saturating_duration_since(Instant::now()))
                    {
                        Ok(msg) => Some(msg),
                        Err(RecvTimeoutError::Timeout) => None,
                        Err(RecvTimeoutError::Disconnected) => break,
                    };
                    if Instant::now() >= next_sample {
                        next_sample = Instant::now() + interval;
                        for &call_id in &talking {
                            if let Some(stats) = session.stats(call_id) {
                                on_event(BackendEvent::Stats { call_id, stats });
                            }
                        }
                    }
                    let Some(msg) = msg else { continue };
                    match msg {
                        Msg::Shutdown => break,
                        Msg::Ev(ev) => {
                            if let Event::CallState { call_id, state, .. } = &ev {
                                match state {
                                    CallState::Confirmed => {
                                        talking.insert(*call_id);
                                    }
                                    CallState::Disconnected => {
                                        talking.remove(call_id);
                                    }
                                    _ => {}
                                }
                            }
                            // O mudo é global no pjsua: volta ao normal quando a chamada termina.
                            if let Event::CallState {
                                state: CallState::Disconnected,
                                ..
                            } = &ev
                            {
                                let _ = session.set_muted(false);
                            }
                            // Transferência confirmada: desliga a nossa chamada.
                            if let Some(id) = crate::call_model::transfer_completed(&ev) {
                                let _ = session.hangup(id);
                            }
                            on_event(BackendEvent::Sip(ev));
                        }
                        Msg::Cmd(Command::Watch(numbers)) => {
                            sync_watch(&session, &mut watched, numbers, &on_event)
                        }
                        Msg::Cmd(cmd) => run_command(&session, cmd, &on_event),
                    }
                }
                // `session` é destruída aqui (cancela o registro e encerra o pjsua).
            })
            .expect("criar thread do backend");
        Backend {
            tx,
            join: Some(join),
        }
    }

    pub fn send(&self, cmd: Command) {
        let _ = self.tx.send(Msg::Cmd(cmd));
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Shutdown);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

fn run_command(session: &Session, cmd: Command, on_event: &impl Fn(BackendEvent)) {
    let err = |what: &str, e: crate::session::SessionError| {
        on_event(BackendEvent::Error(format!("{what}: {e}")));
    };
    match cmd {
        Command::Call(target) => match session.call(&target) {
            Ok(call_id) => on_event(BackendEvent::CallPlaced { call_id, target }),
            Err(e) => err("Não foi possível ligar", e),
        },
        Command::Answer(id) => {
            if let Err(e) = session.answer(id) {
                err("Não foi possível atender", e);
            }
        }
        Command::Reject(id) => {
            if let Err(e) = session.reject(id) {
                err("Não foi possível recusar", e);
            }
        }
        Command::Busy(id) => {
            let _ = session.busy(id);
        }
        Command::Hangup(id) => {
            if let Err(e) = session.hangup(id) {
                err("Não foi possível desligar", e);
            }
        }
        Command::Hold(id) => {
            if let Err(e) = session.hold(id) {
                err("Não foi possível colocar em espera", e);
            }
        }
        Command::Resume(id) => {
            if let Err(e) = session.resume(id) {
                err("Não foi possível retomar", e);
            }
        }
        Command::Transfer(id, target) => {
            if let Err(e) = session.transfer(id, &target) {
                err("Não foi possível transferir", e);
            }
        }
        Command::TransferAttended(id, with) => {
            if let Err(e) = session.transfer_attended(id, with) {
                err("Não foi possível transferir", e);
            }
        }
        Command::Dtmf(id, digits) => {
            if let Err(e) = session.send_dtmf(id, &digits) {
                err("Não foi possível enviar o tom", e);
            }
        }
        Command::Watch(_) => {} // tratado no laço principal
        Command::SetMuted(m) => {
            if let Err(e) = session.set_muted(m) {
                err("Não foi possível alterar o microfone", e);
            }
        }
    }
}

/// Ajusta as assinaturas BLF para exatamente `numbers` (só assina/cancela a diferença).
fn sync_watch(
    session: &Session,
    watched: &mut Vec<(String, pjsua::BuddyId)>,
    numbers: Vec<String>,
    on_event: &impl Fn(BackendEvent),
) {
    watched.retain(|(n, id)| {
        let keep = numbers.contains(n);
        if !keep {
            let _ = session.unwatch(*id);
        }
        keep
    });
    for n in numbers {
        if watched.iter().any(|(w, _)| *w == n) {
            continue;
        }
        match session.watch(&n) {
            Ok(id) => watched.push((n, id)),
            Err(e) => on_event(BackendEvent::Error(format!(
                "Não foi possível monitorar {n}: {e}"
            ))),
        }
    }
}
