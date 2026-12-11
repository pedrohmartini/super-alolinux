//! Estado da interface derivado dos eventos do backend. Puro e determinístico (o relógio é
//! passado de fora), para ser testado sem janela, sem rede e sem PJSIP.

use crate::backend::BackendEvent;
use crate::quality::QualityMonitor;
use pjsua::{BuddyState, CallId, CallState, Event, MediaStatus, MwiSummary, ReconnectCause};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Registration {
    /// Ainda não há conta configurada (primeira execução).
    NotConfigured,
    /// O usuário desconectou de propósito (o programa segue aberto, sem sessão SIP).
    Disconnected,
    /// Iniciando a sessão ou aguardando a resposta do servidor.
    Connecting,
    Registered,
    Failed {
        code: u16,
        reason: String,
    },
    /// Perdeu o registro (ou a rede mudou) e está tentando de novo sozinho.
    Reconnecting {
        attempt: u32,
        in_secs: u32,
        cause: ReconnectCause,
    },
    /// A sessão nem chegou a iniciar (configuração, áudio, rede...).
    StartFailed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Direction {
    Incoming,
    Outgoing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallInfo {
    pub id: CallId,
    pub direction: Direction,
    /// Nome ou ramal do outro lado, já pronto para exibir.
    pub peer: String,
    /// Número/ramal do outro lado (para ligar de volta).
    pub number: String,
    pub state: CallState,
    /// Quando a conversa começou (estado `Confirmed`).
    pub connected_at: Option<Instant>,
    /// Nós colocamos a chamada em espera.
    pub on_hold: bool,
    /// O outro lado nos colocou em espera.
    pub remote_hold: bool,
    /// O servidor abriu o áudio antes de atender (URA ou gravação em "early media").
    pub early_media: bool,
}

impl CallInfo {
    pub fn is_ringing_incoming(&self) -> bool {
        self.direction == Direction::Incoming
            && matches!(self.state, CallState::Incoming | CallState::Early)
    }

    pub fn is_connected(&self) -> bool {
        self.state == CallState::Confirmed
    }

    /// Se o teclado (DTMF) vale: em conversa, ou em chamada nossa em que o servidor já
    /// abriu o áudio e pode estar pedindo uma opção antes de atender.
    pub fn can_send_dtmf(&self) -> bool {
        self.is_connected()
            || (self.direction == Direction::Outgoing
                && self.early_media
                && self.state != CallState::Disconnected)
    }

    pub fn elapsed(&self, now: Instant) -> Option<Duration> {
        self.connected_at.map(|t| now.saturating_duration_since(t))
    }
}

/// Fatos que a interface deve avisar ao usuário (notificação, toast, som...).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    IncomingCall {
        call_id: CallId,
        from: String,
    },
    /// Chegou uma chamada com outra em andamento (chamada em espera): o usuário escolhe
    /// atender (a atual vai para espera) ou recusar.
    IncomingWhileBusy {
        call_id: CallId,
        from: String,
    },
    CallEnded {
        call_id: CallId,
        peer: String,
        number: String,
        direction: Direction,
        /// Duração da conversa; `None` se nunca foi atendida.
        duration: Option<Duration>,
        reason: String,
    },
    /// O servidor confirmou a transferência pedida por nós.
    TransferDone {
        call_id: CallId,
    },
    /// Chegou recado novo na caixa postal.
    NewVoicemail {
        new: u32,
    },
    /// Uma gravação terminou e foi salva.
    RecordingSaved(PathBuf),
    Error(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct CallModel {
    pub registration: Registration,
    /// Todas as chamadas vivas, da mais antiga para a mais nova.
    pub calls: Vec<CallInfo>,
    pub muted: bool,
    /// Caixa postal (último NOTIFY de `message-summary`).
    pub mwi: MwiSummary,
    /// Estado (BLF) dos ramais monitorados, por número.
    pub buddies: Vec<(String, BuddyState)>,
    /// Qualidade do áudio das chamadas vivas.
    quality: HashMap<CallId, QualityMonitor>,
    /// Qualidade da última chamada encerrada (para o resumo depois de desligar).
    last_ended_quality: Option<(CallId, QualityMonitor)>,
    /// Chamadas sendo gravadas.
    recording: HashSet<CallId>,
}

/// Limite de chamadas simultâneas na interface (o PJSIP está configurado para 8).
pub const MAX_CALLS: usize = 4;

impl Default for CallModel {
    fn default() -> Self {
        CallModel::new()
    }
}

/// Número/ramal de `"Maria" <sip:1002@pbx>`, `sip:1002@pbx` ou `1002` (o que se disca de volta).
pub fn peer_number(raw: &str) -> String {
    let raw = raw.trim();
    let uri = match (raw.find('<'), raw.find('>')) {
        (Some(a), Some(b)) if b > a => &raw[a + 1..b],
        _ => raw,
    };
    let uri = uri
        .trim_start_matches("sips:")
        .trim_start_matches("sip:")
        .split(';')
        .next()
        .unwrap_or(uri);
    uri.split('@').next().unwrap_or(uri).to_string()
}

/// Extrai um nome amigável de `"Maria" <sip:1002@pbx>` ou `<sip:1002@pbx>` ou `sip:1002@pbx`.
pub fn display_peer(raw: &str) -> String {
    let raw = raw.trim();
    if let Some(start) = raw.find('"') {
        if let Some(len) = raw[start + 1..].find('"') {
            let name = raw[start + 1..start + 1 + len].trim();
            if !name.is_empty() {
                return name.to_string();
            }
        }
    }
    let uri = match (raw.find('<'), raw.find('>')) {
        (Some(a), Some(b)) if b > a => &raw[a + 1..b],
        _ => raw,
    };
    let uri = uri
        .trim_start_matches("sips:")
        .trim_start_matches("sip:")
        .split(';')
        .next()
        .unwrap_or(uri);
    uri.split('@').next().unwrap_or(uri).to_string()
}

impl CallModel {
    pub fn new() -> Self {
        CallModel {
            registration: Registration::Connecting,
            calls: Vec::new(),
            muted: false,
            mwi: MwiSummary::default(),
            buddies: Vec::new(),
            quality: HashMap::new(),
            last_ended_quality: None,
            recording: HashSet::new(),
        }
    }

    /// Estado BLF do ramal `number`, se estiver sendo monitorado.
    pub fn buddy_state(&self, number: &str) -> Option<BuddyState> {
        self.buddies
            .iter()
            .find(|(n, _)| n == number)
            .map(|(_, s)| *s)
    }

    /// O usuário pode discar agora (sem nenhuma chamada)?
    pub fn can_dial(&self) -> bool {
        self.registration == Registration::Registered && self.calls.is_empty()
    }

    /// Dá para iniciar uma segunda chamada (consulta/transferência assistida)?
    pub fn can_add_call(&self) -> bool {
        self.registration == Registration::Registered
            && self.calls.len() < MAX_CALLS
            && self.current().is_some_and(CallInfo::is_connected)
    }

    pub fn is_recording(&self, id: CallId) -> bool {
        self.recording.contains(&id)
    }

    /// Qualidade do áudio de uma chamada viva (`None` até a primeira leitura).
    pub fn quality(&self, id: CallId) -> Option<&QualityMonitor> {
        self.quality.get(&id)
    }

    /// Qualidade da última chamada encerrada, se chegou a ser medida.
    pub fn last_ended_quality(&self, id: CallId) -> Option<&QualityMonitor> {
        self.last_ended_quality
            .as_ref()
            .filter(|(call, _)| *call == id)
            .map(|(_, q)| q)
    }

    /// A chamada em foco na tela: a primeira que não está em espera nem tocando como
    /// "chamada em espera"; se só houver chamadas tocando, a primeira delas.
    pub fn current(&self) -> Option<&CallInfo> {
        self.calls
            .iter()
            .find(|c| !c.on_hold && !c.is_ringing_incoming())
            .or_else(|| self.calls.iter().find(|c| c.is_ringing_incoming()))
    }

    /// Chamada recebida tocando enquanto outra está em foco.
    pub fn waiting(&self) -> Option<&CallInfo> {
        let cur = self.current()?.id;
        self.calls
            .iter()
            .find(|c| c.id != cur && c.is_ringing_incoming())
    }

    /// Chamadas que colocamos em espera.
    pub fn held(&self) -> impl Iterator<Item = &CallInfo> {
        self.calls.iter().filter(|c| c.on_hold)
    }

    pub fn call(&self, id: CallId) -> Option<&CallInfo> {
        self.calls.iter().find(|c| c.id == id)
    }

    fn call_mut(&mut self, id: CallId) -> Option<&mut CallInfo> {
        self.calls.iter_mut().find(|c| c.id == id)
    }

    /// `raw`: o cabeçalho From / o alvo discado (pode ser vazio).
    fn new_call(id: CallId, direction: Direction, raw: &str, state: CallState) -> CallInfo {
        CallInfo {
            id,
            direction,
            peer: display_peer(raw),
            number: peer_number(raw),
            state,
            connected_at: None,
            on_hold: false,
            remote_hold: false,
            early_media: false,
        }
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.muted = muted;
    }

    /// Atualiza o estado com um evento. Retorna os avisos para o usuário.
    pub fn apply(&mut self, ev: &BackendEvent, now: Instant) -> Vec<Notice> {
        let mut notices = Vec::new();
        match ev {
            BackendEvent::Started
            | BackendEvent::AudioDevices(_)
            | BackendEvent::MicLevel(_)
            | BackendEvent::CallLevels { .. } => {}
            BackendEvent::StartFailed(msg) => {
                self.registration = Registration::StartFailed(msg.clone());
            }
            BackendEvent::Error(msg) => notices.push(Notice::Error(msg.clone())),
            BackendEvent::RecordingStarted(id) => {
                if self.call(*id).is_some() {
                    self.recording.insert(*id);
                }
            }
            BackendEvent::RecordingStopped { call_id, path } => {
                self.recording.remove(call_id);
                notices.push(Notice::RecordingSaved(path.clone()));
            }
            BackendEvent::CallPlaced { call_id, target } => match self.call_mut(*call_id) {
                // O evento Calling do PJSIP pode chegar antes: só completa o nome.
                Some(c) => {
                    c.peer = display_peer(target);
                    c.number = peer_number(target);
                }
                None => self.calls.push(Self::new_call(
                    *call_id,
                    Direction::Outgoing,
                    target,
                    CallState::Calling,
                )),
            },
            BackendEvent::Stats { call_id, stats } => {
                if self.calls.iter().any(|c| c.id == *call_id) {
                    self.quality.entry(*call_id).or_default().record(stats);
                }
            }
            BackendEvent::Sip(sip) => self.apply_sip(sip, now, &mut notices),
        }
        notices
    }

    fn apply_sip(&mut self, ev: &Event, now: Instant, notices: &mut Vec<Notice>) {
        match ev {
            Event::Registration {
                code,
                reason,
                registered,
                ..
            } => {
                self.registration = if *registered {
                    Registration::Registered
                } else {
                    Registration::Failed {
                        code: *code,
                        reason: reason.clone(),
                    }
                };
            }
            Event::Reconnecting {
                attempt,
                in_secs,
                cause,
            } => {
                self.registration = Registration::Reconnecting {
                    attempt: *attempt,
                    in_secs: *in_secs,
                    cause: *cause,
                };
            }
            Event::IncomingCall { call_id, from, .. } => {
                let peer = display_peer(from);
                let busy = !self.calls.is_empty();
                if self.call(*call_id).is_none() {
                    self.calls.push(Self::new_call(
                        *call_id,
                        Direction::Incoming,
                        from,
                        CallState::Incoming,
                    ));
                }
                notices.push(if busy {
                    Notice::IncomingWhileBusy {
                        call_id: *call_id,
                        from: peer,
                    }
                } else {
                    Notice::IncomingCall {
                        call_id: *call_id,
                        from: peer,
                    }
                });
            }
            Event::CallState {
                call_id,
                state,
                status_code,
                reason,
            } => {
                match self.call_mut(*call_id) {
                    Some(c) => {
                        c.state = *state;
                        if *state == CallState::Confirmed && c.connected_at.is_none() {
                            c.connected_at = Some(now);
                        }
                    }
                    // Estado de discagem que chegou antes do `CallPlaced`.
                    None if *state == CallState::Calling => {
                        self.calls
                            .push(Self::new_call(*call_id, Direction::Outgoing, "", *state));
                        return;
                    }
                    None => return, // chamada desconhecida ou já encerrada
                }
                if *state == CallState::Disconnected {
                    if let Some(i) = self.calls.iter().position(|c| c.id == *call_id) {
                        let c = self.calls.remove(i);
                        self.recording.remove(&c.id);
                        if let Some(q) = self.quality.remove(&c.id) {
                            self.last_ended_quality = Some((c.id, q));
                        }
                        let reason = if reason.is_empty() {
                            status_text(*status_code)
                        } else {
                            reason.clone()
                        };
                        notices.push(Notice::CallEnded {
                            call_id: c.id,
                            direction: c.direction,
                            duration: c.elapsed(now),
                            peer: c.peer,
                            number: c.number,
                            reason,
                        });
                    }
                    if self.calls.is_empty() {
                        self.muted = false;
                    }
                }
            }
            Event::MediaState { call_id, status } => {
                if let Some(c) = self.call_mut(*call_id) {
                    match status {
                        MediaStatus::LocalHold => c.on_hold = true,
                        MediaStatus::RemoteHold => c.remote_hold = true,
                        MediaStatus::Active => {
                            c.early_media |= c.connected_at.is_none();
                            c.on_hold = false;
                            c.remote_hold = false;
                        }
                        MediaStatus::None | MediaStatus::Error => {}
                    }
                }
            }
            Event::TransferStatus {
                call_id,
                code,
                text,
                finished: true,
            } => {
                if (200..300).contains(code) {
                    notices.push(Notice::TransferDone { call_id: *call_id });
                } else {
                    notices.push(Notice::Error(format!(
                        "Transferência recusada ({code} {text})"
                    )));
                }
            }
            Event::Buddy { uri, state, .. } => {
                let number = peer_number(uri);
                match self.buddies.iter_mut().find(|(n, _)| *n == number) {
                    Some(e) => e.1 = *state,
                    None => self.buddies.push((number, *state)),
                }
            }
            Event::Mwi { summary, .. } => {
                if summary.new > self.mwi.new {
                    notices.push(Notice::NewVoicemail { new: summary.new });
                }
                self.mwi = *summary;
            }
            Event::TransferStatus { .. } | Event::Dtmf { .. } => {}
        }
    }
}

fn status_text(code: u16) -> String {
    match code {
        0 => String::new(),
        c => format!("código {c}"),
    }
}

/// Se `ev` confirma uma transferência pedida por nós, devolve a chamada que deve ser encerrada:
/// quem transferiu desliga a própria chamada (comportamento padrão dos telefones SIP).
pub fn transfer_completed(ev: &Event) -> Option<CallId> {
    match ev {
        Event::TransferStatus {
            call_id,
            code,
            finished: true,
            ..
        } if (200..300).contains(code) => Some(*call_id),
        _ => None,
    }
}

/// Texto de status do registro para a interface.
pub fn registration_text(r: &Registration, username: &str) -> String {
    match r {
        Registration::NotConfigured => "Configure sua conta para começar".into(),
        Registration::Disconnected => "Desconectado".into(),
        Registration::Connecting => "Conectando…".into(),
        Registration::Registered => format!("Registrado como {username}"),
        Registration::Failed { code, reason } if *code != 0 => {
            format!("Falha no registro ({code} {reason})")
        }
        Registration::Failed { reason, .. } => format!("Falha no registro ({reason})"),
        Registration::Reconnecting {
            attempt,
            in_secs,
            cause,
        } => match cause {
            ReconnectCause::NetworkChanged => "A rede mudou. Reconectando…".into(),
            ReconnectCause::Resumed => "Voltou da suspensão. Reconectando…".into(),
            ReconnectCause::RegistrationLost if *in_secs > 0 => {
                format!("Sem conexão. Nova tentativa em {in_secs} s (tentativa {attempt})")
            }
            ReconnectCause::RegistrationLost => format!("Reconectando… (tentativa {attempt})"),
        },
        Registration::StartFailed(m) => format!("Não foi possível iniciar: {m}"),
    }
}

/// Texto de status da chamada (ex.: `Em chamada • 01:05`).
pub fn call_state_text(c: &CallInfo, now: Instant) -> String {
    match (c.direction, c.state) {
        (_, CallState::Confirmed) if c.on_hold => "Em espera".into(),
        (_, CallState::Confirmed) if c.remote_hold => format!(
            "Em espera pelo outro lado • {}",
            format_duration(c.elapsed(now).unwrap_or_default())
        ),
        (_, CallState::Confirmed) => format!(
            "Em chamada • {}",
            format_duration(c.elapsed(now).unwrap_or_default())
        ),
        (Direction::Incoming, CallState::Incoming | CallState::Early) => "Chamada recebida".into(),
        (_, CallState::Early) => "Tocando…".into(),
        (_, CallState::Connecting) => "Conectando…".into(),
        (_, CallState::Disconnected) => "Encerrando…".into(),
        _ => "Chamando…".into(),
    }
}

/// Frase curta (cabe em um aviso) para o fim de uma chamada.
/// `declined_by_user`: o usuário recusou esta chamada recebida.
pub fn call_ended_text(n: &Notice, declined_by_user: bool) -> Option<String> {
    let Notice::CallEnded {
        peer,
        direction,
        duration,
        reason,
        ..
    } = n
    else {
        return None;
    };
    Some(match (duration, direction) {
        (Some(d), _) => format!("Chamada com {peer} encerrada ({})", format_duration(*d)),
        (None, Direction::Incoming) if declined_by_user => format!("Chamada de {peer} recusada"),
        (None, Direction::Incoming) => format!("Chamada perdida de {peer}"),
        (None, Direction::Outgoing) if reason.is_empty() => format!("{peer} não atendeu"),
        (None, Direction::Outgoing) => format!("Não completou: {reason}"),
    })
}

/// `65` -> `01:05`; `3700` -> `1:01:40`.
pub fn format_duration(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sip(ev: Event) -> BackendEvent {
        BackendEvent::Sip(ev)
    }
    fn reg(ok: bool) -> BackendEvent {
        sip(Event::Registration {
            acc_id: 0,
            code: if ok { 200 } else { 401 },
            reason: if ok { "OK" } else { "Unauthorized" }.into(),
            registered: ok,
        })
    }
    fn state(call_id: CallId, s: CallState, code: u16, reason: &str) -> BackendEvent {
        sip(Event::CallState {
            call_id,
            state: s,
            status_code: code,
            reason: reason.into(),
        })
    }
    fn incoming(call_id: CallId, from: &str) -> BackendEvent {
        sip(Event::IncomingCall {
            call_id,
            acc_id: 0,
            from: from.into(),
        })
    }

    #[test]
    fn peer_names() {
        assert_eq!(
            display_peer("\"Maria Souza\" <sip:1002@pbx.local>"),
            "Maria Souza"
        );
        assert_eq!(display_peer("<sip:1002@pbx.local>"), "1002");
        assert_eq!(
            display_peer("sip:1002@pbx.local:5060;transport=tcp"),
            "1002"
        );
        assert_eq!(display_peer("\"\" <sip:1002@x>"), "1002");
        assert_eq!(display_peer("sips:+5511999@x"), "+5511999");
        assert_eq!(display_peer("1002"), "1002");
    }

    #[test]
    fn peer_numbers() {
        assert_eq!(peer_number("\"Maria\" <sip:1002@pbx.local>"), "1002");
        assert_eq!(peer_number("sip:+5511999@x;user=phone"), "+5511999");
        assert_eq!(peer_number("1002"), "1002");
        assert_eq!(peer_number(""), "");
    }

    #[test]
    fn status_texts() {
        let t0 = Instant::now();
        let mut m = CallModel::new();
        assert_eq!(registration_text(&m.registration, "1001"), "Conectando…");
        assert_eq!(
            registration_text(&Registration::NotConfigured, ""),
            "Configure sua conta para começar"
        );
        assert_eq!(
            registration_text(&Registration::Disconnected, "1001"),
            "Desconectado"
        );
        m.apply(&reg(true), t0);
        assert_eq!(
            registration_text(&m.registration, "1001"),
            "Registrado como 1001"
        );
        m.apply(&reg(false), t0);
        assert_eq!(
            registration_text(&m.registration, "1001"),
            "Falha no registro (401 Unauthorized)"
        );

        m.apply(
            &BackendEvent::CallPlaced {
                call_id: 1,
                target: "1002".into(),
            },
            t0,
        );
        assert_eq!(call_state_text(m.current().unwrap(), t0), "Chamando…");
        m.apply(&state(1, CallState::Early, 180, "Ringing"), t0);
        assert_eq!(call_state_text(m.current().unwrap(), t0), "Tocando…");
        m.apply(&state(1, CallState::Confirmed, 200, "OK"), t0);
        assert_eq!(
            call_state_text(m.current().unwrap(), t0 + Duration::from_secs(65)),
            "Em chamada • 01:05"
        );

        let mut m = CallModel::new();
        m.apply(&incoming(2, "<sip:1005@pbx>"), t0);
        assert_eq!(
            call_state_text(m.current().unwrap(), t0),
            "Chamada recebida"
        );
    }

    #[test]
    fn call_ended_phrases() {
        let ended = |direction, duration, reason: &str| Notice::CallEnded {
            call_id: 1,
            peer: "1002".into(),
            number: "1002".into(),
            direction,
            duration,
            reason: reason.into(),
        };
        let text = |n: &Notice, declined| call_ended_text(n, declined).unwrap();
        let s65 = Some(Duration::from_secs(65));
        assert_eq!(
            text(&ended(Direction::Outgoing, s65, "OK"), false),
            "Chamada com 1002 encerrada (01:05)"
        );
        assert_eq!(
            text(&ended(Direction::Incoming, None, "Declined"), true),
            "Chamada de 1002 recusada"
        );
        assert_eq!(
            text(
                &ended(Direction::Incoming, None, "Request Terminated"),
                false
            ),
            "Chamada perdida de 1002"
        );
        assert_eq!(
            text(&ended(Direction::Outgoing, None, "Not Found"), false),
            "Não completou: Not Found"
        );
        assert_eq!(
            text(&ended(Direction::Outgoing, None, ""), false),
            "1002 não atendeu"
        );
        assert_eq!(call_ended_text(&Notice::Error("x".into()), false), None);
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration(Duration::from_secs(5)), "00:05");
        assert_eq!(format_duration(Duration::from_secs(65)), "01:05");
        assert_eq!(format_duration(Duration::from_secs(3700)), "1:01:40");
    }

    #[test]
    fn reconnecting_status_and_recovery() {
        let t0 = Instant::now();
        let mut m = CallModel::new();
        m.apply(&reg(true), t0);
        assert!(m.can_dial());

        let lost = |attempt, in_secs, cause| {
            BackendEvent::Sip(Event::Reconnecting {
                attempt,
                in_secs,
                cause,
            })
        };
        // perdeu o registro: não disca, e o texto diz quando tenta de novo
        m.apply(&reg(false), t0);
        m.apply(&lost(2, 5, ReconnectCause::RegistrationLost), t0);
        assert!(!m.can_dial());
        assert_eq!(
            registration_text(&m.registration, "1001"),
            "Sem conexão. Nova tentativa em 5 s (tentativa 2)"
        );
        // a rede mudou / voltou da suspensão: textos próprios
        m.apply(&lost(1, 0, ReconnectCause::NetworkChanged), t0);
        assert_eq!(
            registration_text(&m.registration, "1001"),
            "A rede mudou. Reconectando…"
        );
        m.apply(&lost(1, 0, ReconnectCause::Resumed), t0);
        assert_eq!(
            registration_text(&m.registration, "1001"),
            "Voltou da suspensão. Reconectando…"
        );
        m.apply(&lost(3, 0, ReconnectCause::RegistrationLost), t0);
        assert_eq!(
            registration_text(&m.registration, "1001"),
            "Reconectando… (tentativa 3)"
        );
        // registrou de novo: volta ao normal
        m.apply(&reg(true), t0);
        assert_eq!(m.registration, Registration::Registered);
        assert!(m.can_dial());
    }

    #[test]
    fn registration_flow_and_can_dial() {
        let t0 = Instant::now();
        let mut m = CallModel::new();
        assert_eq!(m.registration, Registration::Connecting);
        assert!(!m.can_dial());
        m.apply(&BackendEvent::Started, t0);
        m.apply(&reg(false), t0);
        assert_eq!(
            m.registration,
            Registration::Failed {
                code: 401,
                reason: "Unauthorized".into()
            }
        );
        m.apply(&reg(true), t0);
        assert!(m.can_dial());
        m.apply(&BackendEvent::StartFailed("sem áudio".into()), t0);
        assert_eq!(
            m.registration,
            Registration::StartFailed("sem áudio".into())
        );
        assert!(!m.can_dial());
    }

    #[test]
    fn outgoing_call_lifecycle() {
        let t0 = Instant::now();
        let mut m = CallModel::new();
        m.apply(&reg(true), t0);
        m.apply(
            &BackendEvent::CallPlaced {
                call_id: 3,
                target: "1002".into(),
            },
            t0,
        );
        let c = m.current().cloned().unwrap();
        assert_eq!(
            (c.direction, c.peer.as_str(), c.state),
            (Direction::Outgoing, "1002", CallState::Calling)
        );
        assert!(!m.can_dial());

        m.apply(&state(3, CallState::Early, 180, "Ringing"), t0);
        assert_eq!(m.current().unwrap().state, CallState::Early);
        assert!(!m.current().unwrap().is_ringing_incoming());

        let t1 = t0 + Duration::from_secs(2);
        m.apply(&state(3, CallState::Confirmed, 200, "OK"), t1);
        let c = m.current().unwrap();
        assert!(c.is_connected());
        assert_eq!(
            c.elapsed(t1 + Duration::from_secs(65)),
            Some(Duration::from_secs(65))
        );

        let n = m.apply(
            &state(3, CallState::Disconnected, 200, "Normal call clearing"),
            t1 + Duration::from_secs(10),
        );
        assert!(m.calls.is_empty());
        assert!(m.can_dial());
        assert_eq!(
            n,
            vec![Notice::CallEnded {
                call_id: 3,
                direction: Direction::Outgoing,
                peer: "1002".into(),
                number: "1002".into(),
                duration: Some(Duration::from_secs(10)),
                reason: "Normal call clearing".into()
            }]
        );
    }

    #[test]
    fn calling_event_before_call_placed() {
        // Os callbacks do PJSIP podem vencer a resposta de `make_call`.
        let t0 = Instant::now();
        let mut m = CallModel::new();
        m.apply(&reg(true), t0);
        m.apply(&state(7, CallState::Calling, 0, ""), t0);
        assert_eq!(m.current().unwrap().peer, "");
        m.apply(
            &BackendEvent::CallPlaced {
                call_id: 7,
                target: "sip:1002@pbx".into(),
            },
            t0,
        );
        let c = m.current().unwrap();
        assert_eq!(
            (c.id, c.peer.as_str(), c.direction),
            (7, "1002", Direction::Outgoing)
        );
    }

    #[test]
    fn incoming_call_answered_then_remote_hangup() {
        let t0 = Instant::now();
        let mut m = CallModel::new();
        m.apply(&reg(true), t0);
        let n = m.apply(&incoming(1, "\"Ana\" <sip:1005@pbx>"), t0);
        assert_eq!(
            n,
            vec![Notice::IncomingCall {
                call_id: 1,
                from: "Ana".into()
            }]
        );
        assert!(m.current().unwrap().is_ringing_incoming());

        m.apply(&state(1, CallState::Confirmed, 200, "OK"), t0);
        assert!(!m.current().unwrap().is_ringing_incoming());
        let n = m.apply(
            &state(1, CallState::Disconnected, 200, ""),
            t0 + Duration::from_secs(3),
        );
        assert_eq!(
            n,
            vec![Notice::CallEnded {
                call_id: 1,
                direction: Direction::Incoming,
                peer: "Ana".into(),
                number: "1005".into(),
                duration: Some(Duration::from_secs(3)),
                reason: "código 200".into()
            }]
        );
    }

    #[test]
    fn missed_call_has_no_duration() {
        let t0 = Instant::now();
        let mut m = CallModel::new();
        m.apply(&incoming(2, "<sip:1009@pbx>"), t0);
        let n = m.apply(
            &state(2, CallState::Disconnected, 487, "Request Terminated"),
            t0,
        );
        assert_eq!(
            n,
            vec![Notice::CallEnded {
                call_id: 2,
                direction: Direction::Incoming,
                peer: "1009".into(),
                number: "1009".into(),
                duration: None,
                reason: "Request Terminated".into()
            }]
        );
    }

    fn media(call_id: CallId, status: MediaStatus) -> BackendEvent {
        sip(Event::MediaState { call_id, status })
    }

    #[test]
    fn second_incoming_call_is_waiting_and_does_not_replace_current() {
        let t0 = Instant::now();
        let mut m = CallModel::new();
        m.apply(&incoming(1, "<sip:1001@pbx>"), t0);
        m.apply(&state(1, CallState::Confirmed, 200, "OK"), t0);
        let n = m.apply(&incoming(2, "<sip:1002@pbx>"), t0);
        assert_eq!(
            n,
            vec![Notice::IncomingWhileBusy {
                call_id: 2,
                from: "1002".into()
            }]
        );
        assert_eq!(m.current().unwrap().id, 1);
        assert_eq!(m.waiting().unwrap().id, 2);
        // Recusada: some da lista e a atual continua.
        let n = m.apply(&state(2, CallState::Disconnected, 486, "Busy Here"), t0);
        assert_eq!(n.len(), 1);
        assert!(m.waiting().is_none());
        assert_eq!(m.current().unwrap().id, 1);
    }

    #[test]
    fn hold_swap_and_second_call_flow() {
        let t0 = Instant::now();
        let mut m = CallModel::new();
        m.apply(&reg(true), t0);
        m.apply(&incoming(1, "<sip:1002@pbx>"), t0);
        m.apply(&state(1, CallState::Confirmed, 200, "OK"), t0);
        assert!(m.can_add_call());
        assert!(!m.can_dial());

        // Em espera: a chamada 1 sai de foco e uma nova pode ser discada.
        m.apply(&media(1, MediaStatus::LocalHold), t0);
        assert!(m.current().is_none());
        assert_eq!(m.held().count(), 1);
        assert!(!m.can_add_call());
        m.apply(
            &BackendEvent::CallPlaced {
                call_id: 2,
                target: "1003".into(),
            },
            t0,
        );
        m.apply(&state(2, CallState::Confirmed, 200, "OK"), t0);
        assert_eq!(m.current().unwrap().id, 2);
        assert_eq!(m.held().map(|c| c.id).collect::<Vec<_>>(), vec![1]);
        assert_eq!(call_state_text(m.call(1).unwrap(), t0), "Em espera");

        // Troca: 2 para espera, 1 volta.
        m.apply(&media(2, MediaStatus::LocalHold), t0);
        m.apply(&media(1, MediaStatus::Active), t0);
        assert_eq!(m.current().unwrap().id, 1);
        assert_eq!(m.held().map(|c| c.id).collect::<Vec<_>>(), vec![2]);

        // Encerrar a ativa deixa só a que está em espera (sem foco), e o mudo persiste.
        m.set_muted(true);
        m.apply(&state(1, CallState::Disconnected, 200, "OK"), t0);
        assert!(m.current().is_none());
        assert!(m.muted);
        m.apply(&state(2, CallState::Disconnected, 200, "OK"), t0);
        assert!(!m.muted);
        assert!(m.can_dial());
    }

    #[test]
    fn remote_hold_is_shown_and_cleared() {
        let t0 = Instant::now();
        let mut m = CallModel::new();
        m.apply(&incoming(1, "<sip:1002@pbx>"), t0);
        m.apply(&state(1, CallState::Confirmed, 200, "OK"), t0);
        m.apply(&media(1, MediaStatus::RemoteHold), t0);
        assert!(call_state_text(m.current().unwrap(), t0).starts_with("Em espera pelo outro lado"));
        assert_eq!(m.held().count(), 0); // continua em foco: nós não seguramos
        m.apply(&media(1, MediaStatus::Active), t0);
        assert!(call_state_text(m.current().unwrap(), t0).starts_with("Em chamada"));
    }

    #[test]
    fn keypad_works_when_the_server_talks_before_answering() {
        let t0 = Instant::now();
        let mut m = CallModel::new();
        m.apply(&state(1, CallState::Calling, 0, ""), t0);
        m.apply(&state(1, CallState::Early, 180, "Ringing"), t0);
        assert!(!m.current().unwrap().can_send_dtmf()); // sem áudio ainda
        m.apply(&media(1, MediaStatus::Active), t0);
        m.apply(&state(1, CallState::Early, 183, "Session Progress"), t0);
        assert!(m.current().unwrap().can_send_dtmf());
        assert!(!m.current().unwrap().is_connected());
        m.apply(&state(1, CallState::Confirmed, 200, "OK"), t0);
        assert!(m.current().unwrap().can_send_dtmf());
    }

    #[test]
    fn keypad_stays_off_for_an_unanswered_incoming_call() {
        let t0 = Instant::now();
        let mut m = CallModel::new();
        m.apply(&incoming(1, "<sip:1002@pbx>"), t0);
        m.apply(&media(1, MediaStatus::Active), t0);
        assert!(!m.current().unwrap().can_send_dtmf());
    }

    #[test]
    fn mute_resets_when_call_ends() {
        let t0 = Instant::now();
        let mut m = CallModel::new();
        m.apply(&incoming(1, "<sip:1001@pbx>"), t0);
        m.set_muted(true);
        assert!(m.muted);
        m.apply(&state(1, CallState::Disconnected, 200, "OK"), t0);
        assert!(!m.muted);
    }

    #[test]
    fn transfer_results_become_notices_only_when_final() {
        let t0 = Instant::now();
        let mut m = CallModel::new();
        let st = |code: u16, text: &str, finished: bool| {
            sip(Event::TransferStatus {
                call_id: 4,
                code,
                text: text.into(),
                finished,
            })
        };
        assert!(m.apply(&st(100, "Trying", false), t0).is_empty());
        assert!(m.apply(&st(180, "Ringing", false), t0).is_empty());
        assert_eq!(
            m.apply(&st(200, "OK", true), t0),
            vec![Notice::TransferDone { call_id: 4 }]
        );
        assert_eq!(
            m.apply(&st(400, "Bad Request", true), t0),
            vec![Notice::Error(
                "Transferência recusada (400 Bad Request)".into()
            )]
        );
    }

    #[test]
    fn only_a_final_2xx_transfer_ends_our_call() {
        let st = |code: u16, finished: bool| Event::TransferStatus {
            call_id: 9,
            code,
            text: String::new(),
            finished,
        };
        assert_eq!(transfer_completed(&st(200, true)), Some(9));
        assert_eq!(transfer_completed(&st(202, true)), Some(9));
        assert_eq!(transfer_completed(&st(200, false)), None); // ainda não é o final
        assert_eq!(transfer_completed(&st(180, false)), None);
        assert_eq!(transfer_completed(&st(400, true)), None);
        assert_eq!(transfer_completed(&st(603, true)), None);
        assert_eq!(
            transfer_completed(&Event::Dtmf {
                call_id: 9,
                digit: '1'
            }),
            None
        );
    }

    #[test]
    fn errors_become_notices_and_unknown_events_are_ignored() {
        let t0 = Instant::now();
        let mut m = CallModel::new();
        let n = m.apply(&BackendEvent::Error("falhou".into()), t0);
        assert_eq!(n, vec![Notice::Error("falhou".into())]);
        assert!(m
            .apply(&state(99, CallState::Confirmed, 200, "OK"), t0)
            .is_empty());
        assert!(m.calls.is_empty());
        assert!(m
            .apply(&state(99, CallState::Disconnected, 200, "OK"), t0)
            .is_empty());
    }

    #[test]
    fn recording_state_follows_backend_events() {
        let t0 = Instant::now();
        let mut m = CallModel::new();
        m.apply(&incoming(1, "<sip:1002@pbx>"), t0);
        m.apply(&state(1, CallState::Confirmed, 200, "OK"), t0);
        m.apply(&BackendEvent::RecordingStarted(1), t0);
        assert!(m.is_recording(1));
        let path = PathBuf::from("/tmp/a.wav");
        let n = m.apply(
            &BackendEvent::RecordingStopped {
                call_id: 1,
                path: path.clone(),
            },
            t0,
        );
        assert!(!m.is_recording(1));
        assert_eq!(n, vec![Notice::RecordingSaved(path)]);

        // chamada encerrada: o id (reaproveitado pelo pjsua) não nasce "gravando"
        m.apply(&BackendEvent::RecordingStarted(1), t0);
        m.apply(&state(1, CallState::Disconnected, 200, "OK"), t0);
        assert!(!m.is_recording(1));
        m.apply(&BackendEvent::RecordingStarted(1), t0);
        assert!(!m.is_recording(1), "chamada inexistente");
    }

    #[test]
    fn buddies_and_voicemail() {
        let mut m = CallModel::new();
        let now = Instant::now();
        let buddy = |state| {
            BackendEvent::Sip(Event::Buddy {
                buddy_id: 0,
                uri: "sip:1002@pbx".into(),
                state,
            })
        };
        assert_eq!(m.buddy_state("1002"), None);
        m.apply(&buddy(BuddyState::Idle), now);
        assert_eq!(m.buddy_state("1002"), Some(BuddyState::Idle));
        m.apply(&buddy(BuddyState::Ringing), now);
        assert_eq!(m.buddy_state("1002"), Some(BuddyState::Ringing));
        assert_eq!(m.buddies.len(), 1);

        let mwi = |new, old| {
            BackendEvent::Sip(Event::Mwi {
                acc_id: 0,
                summary: MwiSummary {
                    waiting: new > 0,
                    new,
                    old,
                },
            })
        };
        assert_eq!(
            m.apply(&mwi(1, 0), now),
            vec![Notice::NewVoicemail { new: 1 }]
        );
        // sem recado novo a mais: não avisa de novo
        assert!(m.apply(&mwi(1, 0), now).is_empty());
        assert!(m.apply(&mwi(0, 1), now).is_empty());
        assert!(!m.mwi.waiting);
    }

    #[test]
    fn quality_follows_the_call_and_survives_hangup_as_summary() {
        let t0 = Instant::now();
        let mut m = CallModel::new();
        m.apply(
            &BackendEvent::CallPlaced {
                call_id: 5,
                target: "1002".into(),
            },
            t0,
        );
        let stats = |secs: u32| BackendEvent::Stats {
            call_id: 5,
            stats: pjsua::CallStats {
                rx_packets: 50 * secs,
                tx_packets: 50 * secs,
                rtt_ms: Some(25.0),
                ..Default::default()
            },
        };
        assert!(m.quality(5).is_none());
        m.apply(&stats(2), t0);
        m.apply(&stats(4), t0);
        assert_eq!(m.quality(5).unwrap().points().len(), 2);

        // leitura de uma chamada que não existe (já desligou): ignorada
        m.apply(
            &BackendEvent::Stats {
                call_id: 99,
                stats: Default::default(),
            },
            t0,
        );
        assert!(m.quality(99).is_none());

        m.apply(&state(5, CallState::Disconnected, 200, "OK"), t0);
        assert!(m.quality(5).is_none());
        let q = m.last_ended_quality(5).expect("resumo guardado");
        assert_eq!(q.summary().unwrap().samples, 2);
        assert!(m.last_ended_quality(6).is_none());
    }
}
