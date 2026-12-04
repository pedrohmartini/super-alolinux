//! Thread dona da `Session`: a interface envia comandos e recebe eventos, sem nunca bloquear
//! (discar pode resolver DNS; o pjsua pode demorar para responder).

use crate::config::Config;
use crate::eventlog::EventLog;
use crate::session::{Session, SessionOptions};
use pjsua::{AudioDevice, CallId, CallState, Event, Ringtone};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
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
    /// Começa a gravar uma chamada atendida em `<dir>/<name>.wav`.
    StartRecording {
        call_id: CallId,
        dir: PathBuf,
        name: String,
    },
    /// Termina a gravação (o fim da chamada também termina).
    StopRecording(CallId),
    /// Passa a monitorar o estado (BLF) destes ramais, no lugar dos que já eram monitorados.
    Watch(Vec<String>),
    /// Teste do microfone: `Some(dispositivo)` começa (`Some(None)` = padrão do sistema),
    /// `None` termina. Envia [`BackendEvent::MicLevel`] enquanto durar.
    MicTest(Option<Option<String>>),
    /// Ganho do microfone em % (100 = sem alteração, até 200), valendo na hora.
    SetMicGain(u32),
    /// Volume do fone/alto-falante em % (100 = sem alteração, até 200), valendo na hora.
    SetSpeakerVolume(u32),
    /// Volume do toque em % (100 = volume original, até 200), valendo na hora.
    SetRingtoneVolume(u32),
    /// Teste do toque: `true` toca até receber `false` (ou chegar uma chamada).
    RingTest(bool),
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
    /// Nível do microfone (0.0 a 1.0) durante o teste do microfone.
    MicLevel(f32),
    /// Níveis do áudio da conversa (0.0 a 1.0), a cada ~100 ms enquanto há chamada atendida.
    CallLevels {
        mic: f32,
        speaker: f32,
    },
    /// A gravação da chamada começou.
    RecordingStarted(CallId),
    /// A gravação terminou (o PJSIP fecha o arquivo alguns milissegundos depois).
    RecordingStopped {
        call_id: CallId,
        path: PathBuf,
    },
    /// Falha de um comando (mensagem pronta para o usuário).
    Error(String),
}

enum Msg {
    Cmd(Command),
    Ev(Event),
    Shutdown,
}

/// Acompanha as chamadas para decidir qual toque deve estar tocando.
#[derive(Default)]
struct RingTracker {
    /// Chamadas recebidas ainda não atendidas.
    ringing: HashSet<CallId>,
    /// Demais chamadas (discadas por nós ou já atendidas).
    active: HashSet<CallId>,
}

impl RingTracker {
    fn on_event(&mut self, ev: &Event) {
        match ev {
            Event::IncomingCall { call_id, .. } => {
                self.active.remove(call_id);
                self.ringing.insert(*call_id);
            }
            Event::CallState { call_id, state, .. } => match state {
                CallState::Disconnected => {
                    self.ringing.remove(call_id);
                    self.active.remove(call_id);
                }
                CallState::Incoming => {
                    if !self.active.contains(call_id) {
                        self.ringing.insert(*call_id);
                    }
                }
                CallState::Confirmed => {
                    self.ringing.remove(call_id);
                    self.active.insert(*call_id);
                }
                _ => {
                    if !self.ringing.contains(call_id) {
                        self.active.insert(*call_id);
                    }
                }
            },
            _ => {}
        }
    }

    /// Atender, recusar ou desligar: o toque dessa chamada para na hora, sem esperar o PJSIP.
    fn on_command(&mut self, cmd: &Command) {
        if let Command::Answer(id) | Command::Reject(id) | Command::Busy(id) | Command::Hangup(id) =
            cmd
        {
            if self.ringing.remove(id) && matches!(cmd, Command::Answer(_)) {
                self.active.insert(*id);
            }
        }
    }

    fn desired(&self) -> Option<Ringtone> {
        if self.ringing.is_empty() {
            None
        } else if self.active.is_empty() {
            Some(Ringtone::Ring)
        } else {
            Some(Ringtone::Waiting)
        }
    }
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
                let log = opts
                    .event_log
                    .clone()
                    .map(|c| RefCell::new(EventLog::new(c)));
                if let Some(log) = &log {
                    log.borrow_mut().write(&format!(
                        "Super AloLinux {}: conectando ao servidor {} (ramal {}, {:?})",
                        env!("CARGO_PKG_VERSION"),
                        config.account.server,
                        config.account.username,
                        config.account.transport,
                    ));
                }
                // Tudo o que sai para a interface passa antes pelo registro.
                let on_event = |ev: BackendEvent| {
                    if let Some(log) = &log {
                        log.borrow_mut().event(&ev);
                    }
                    on_event(ev)
                };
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
                let mut rings = RingTracker::default();
                let mut ring_now: Option<Ringtone> = None;
                let mut ring_testing = false;
                let mut ring_test_now: Option<Ringtone> = None;
                let mut mic_testing = false;
                const MIC_POLL: Duration = Duration::from_millis(60);
                let mut next_mic = Instant::now();
                let mut watched: Vec<(String, pjsua::BuddyId)> = Vec::new();
                // Chamadas com conversa em andamento, para medir a qualidade do áudio.
                let mut talking: HashSet<CallId> = HashSet::new();
                let interval = Duration::from_secs(crate::quality::SAMPLE_INTERVAL_SECS);
                let mut next_sample = Instant::now() + interval;
                // Gravações em andamento (chamada → arquivo).
                let mut recording: HashMap<CallId, PathBuf> = HashMap::new();
                loop {
                    let polling = mic_testing || !talking.is_empty();
                    let wake = if polling {
                        next_sample.min(next_mic)
                    } else {
                        next_sample
                    };
                    let msg = match rx.recv_timeout(wake.saturating_duration_since(Instant::now()))
                    {
                        Ok(msg) => Some(msg),
                        Err(RecvTimeoutError::Timeout) => None,
                        Err(RecvTimeoutError::Disconnected) => break,
                    };
                    if polling && Instant::now() >= next_mic {
                        next_mic = Instant::now() + MIC_POLL;
                        if mic_testing {
                            on_event(BackendEvent::MicLevel(session.mic_level()));
                        } else {
                            let (mic, speaker) = session.call_levels();
                            on_event(BackendEvent::CallLevels { mic, speaker });
                        }
                    }
                    if Instant::now() >= next_sample {
                        next_sample = Instant::now() + interval;
                        for &call_id in &talking {
                            if let Some(stats) = session.stats(call_id) {
                                on_event(BackendEvent::Stats { call_id, stats });
                            }
                        }
                    }
                    let Some(msg) = msg else { continue };
                    if let (Msg::Cmd(cmd), Some(log)) = (&msg, &log) {
                        log.borrow_mut().command(cmd);
                    }
                    match msg {
                        Msg::Shutdown => break,
                        Msg::Ev(ev) => {
                            match &ev {
                                // Espera/retomada: religa (ou desliga) o gravador.
                                Event::MediaState { call_id, .. } => {
                                    session.sync_recording(*call_id)
                                }
                                Event::CallState {
                                    call_id,
                                    state: CallState::Disconnected,
                                    ..
                                } => stop_recording(&session, &mut recording, *call_id, &on_event),
                                _ => {}
                            }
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
                            rings.on_event(&ev);
                            on_event(BackendEvent::Sip(ev));
                        }
                        Msg::Cmd(Command::Watch(numbers)) => {
                            sync_watch(&session, &mut watched, numbers, &on_event)
                        }
                        Msg::Cmd(Command::StartRecording { call_id, dir, name }) => {
                            match session.start_recording(call_id, &dir, &name) {
                                Ok(path) => {
                                    recording.insert(call_id, path);
                                    on_event(BackendEvent::RecordingStarted(call_id));
                                }
                                Err(e) => on_event(BackendEvent::Error(format!(
                                    "Não foi possível gravar: {e}"
                                ))),
                            }
                        }
                        Msg::Cmd(Command::StopRecording(id)) => {
                            stop_recording(&session, &mut recording, id, &on_event)
                        }
                        Msg::Cmd(Command::MicTest(req)) => {
                            mic_testing = req.is_some();
                            if let Err(e) = session.mic_test(req.as_ref().map(|d| d.as_deref())) {
                                mic_testing = false;
                                on_event(BackendEvent::Error(format!("Teste do microfone: {e}")));
                            }
                            next_mic = Instant::now();
                        }
                        Msg::Cmd(Command::RingTest(on)) => ring_testing = on,
                        Msg::Cmd(cmd) => {
                            // Chamada nova usa o microfone: o teste termina.
                            if mic_testing && matches!(cmd, Command::Call(_) | Command::Answer(_)) {
                                mic_testing = false;
                                let _ = session.mic_test(None);
                            }
                            rings.on_command(&cmd);
                            run_command(&session, cmd, &on_event)
                        }
                    }
                    // Só quando muda: uma falha (dispositivo ocupado) é avisada uma vez, não a cada evento.
                    // Uma chamada de verdade tocando encerra o teste do toque.
                    let want = rings.desired();
                    if want.is_some() {
                        ring_testing = false;
                    }
                    let want_test = ring_testing.then_some(Ringtone::Ring);
                    if (want, want_test) != (ring_now, ring_test_now) {
                        let result = if ring_testing {
                            session.test_ringtone(true)
                        } else {
                            session.set_ringtone(want)
                        };
                        ring_now = want;
                        ring_test_now = want_test;
                        if let Err(e) = result {
                            on_event(BackendEvent::Error(format!("Toque de chamada: {e}")));
                        }
                    }
                }
                // Saindo no meio de uma chamada: fecha os arquivos antes de encerrar o pjsua.
                for id in recording.keys().copied().collect::<Vec<_>>() {
                    stop_recording(&session, &mut recording, id, &on_event);
                }
                if let Some(log) = &log {
                    log.borrow_mut().write("Sessão SIP encerrada");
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
            // Histórico e tela ficam com o número limpo, sem o prefixo de linha externa.
            Ok(call_id) => on_event(BackendEvent::CallPlaced {
                call_id,
                target: crate::dialing::clean_target(&target),
            }),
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
        Command::Watch(_)
        | Command::MicTest(_)
        | Command::RingTest(_)
        | Command::StartRecording { .. }
        | Command::StopRecording(_) => {} // tratados no laço principal
        Command::SetSpeakerVolume(v) => {
            if let Err(e) = session.set_speaker_volume(v) {
                err("Não foi possível ajustar o volume", e);
            }
        }
        Command::SetRingtoneVolume(v) => {
            if let Err(e) = session.set_ringtone_volume(v) {
                err("Não foi possível ajustar o volume do toque", e);
            }
        }
        Command::SetMicGain(g) => {
            if let Err(e) = session.set_mic_gain(g) {
                err("Não foi possível ajustar o ganho", e);
            }
        }
        Command::SetMuted(m) => {
            if let Err(e) = session.set_muted(m) {
                err("Não foi possível alterar o microfone", e);
            }
        }
    }
}

fn stop_recording(
    session: &Session,
    recording: &mut HashMap<CallId, PathBuf>,
    call_id: CallId,
    on_event: &impl Fn(BackendEvent),
) {
    if let Some(path) = recording.remove(&call_id) {
        session.stop_recording(call_id);
        on_event(BackendEvent::RecordingStopped { call_id, path });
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

#[cfg(test)]
mod ring_tests {
    use super::*;

    fn incoming(id: CallId) -> Event {
        Event::IncomingCall {
            call_id: id,
            acc_id: 0,
            from: "x".into(),
        }
    }
    fn state(id: CallId, state: CallState) -> Event {
        Event::CallState {
            call_id: id,
            state,
            status_code: 0,
            reason: String::new(),
        }
    }

    #[test]
    fn rings_until_answered() {
        let mut t = RingTracker::default();
        assert_eq!(t.desired(), None);
        t.on_event(&incoming(1));
        t.on_event(&state(1, CallState::Early));
        assert_eq!(t.desired(), Some(Ringtone::Ring));
        t.on_command(&Command::Answer(1));
        assert_eq!(t.desired(), None);
        t.on_event(&state(1, CallState::Confirmed));
        assert_eq!(t.desired(), None);
    }

    #[test]
    fn waiting_beep_during_a_call_and_ring_after() {
        let mut t = RingTracker::default();
        t.on_event(&state(1, CallState::Calling)); // chamada discada por nós
        t.on_event(&state(1, CallState::Confirmed));
        t.on_event(&incoming(2));
        assert_eq!(t.desired(), Some(Ringtone::Waiting));
        t.on_event(&state(1, CallState::Disconnected));
        assert_eq!(t.desired(), Some(Ringtone::Ring));
        t.on_event(&state(2, CallState::Disconnected)); // o chamador desistiu
        assert_eq!(t.desired(), None);
    }

    #[test]
    fn reject_and_state_before_incoming_event() {
        let mut t = RingTracker::default();
        t.on_event(&state(3, CallState::Incoming)); // CallState pode chegar antes
        assert_eq!(t.desired(), Some(Ringtone::Ring));
        t.on_event(&incoming(3));
        t.on_command(&Command::Reject(3));
        assert_eq!(t.desired(), None);
    }
}
