//! Registro de eventos: um arquivo de texto com o que aconteceu no registro SIP e em cada
//! chamada (códigos e motivos devolvidos pelo servidor), para o usuário diagnosticar falhas.
//!
//! Nunca grava senhas nem os tons DTMF (podem ser a senha da caixa postal ou de um banco).

use crate::backend::{BackendEvent, Command};
use pjsua::{CallId, CallState, Event, MediaStatus, ReconnectCause};
use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Passando deste tamanho, o arquivo vira `<nome>.1` (o anterior é descartado).
const MAX_BYTES: u64 = 1024 * 1024;

/// Onde gravar e como escrever a data/hora (a interface fornece o horário local).
#[derive(Debug, Clone)]
pub struct EventLogConfig {
    pub path: PathBuf,
    pub clock: fn() -> String,
}

#[derive(Default)]
struct Call {
    /// Último par (estado, código) anotado, para não repetir linhas.
    last: Option<(CallState, u16)>,
    answered: Option<Instant>,
    media: Option<MediaStatus>,
}

/// Transforma comandos e eventos em linhas legíveis (sem E/S).
#[derive(Default)]
pub struct Describer {
    calls: HashMap<CallId, Call>,
    /// Último resultado de registro anotado (o registro se renova a cada poucos minutos).
    registration: Option<(u16, bool)>,
}

/// Texto vindo da rede: sem quebras de linha ou controles (não forja linhas) e curto.
fn clean(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(200)
        .collect()
}

/// Explicação em português dos códigos SIP mais comuns numa chamada que não completou.
fn explain(code: u16) -> Option<&'static str> {
    Some(match code {
        401 | 407 => "falha de autenticação",
        403 => "o servidor recusou",
        404 => "número não encontrado",
        408 => "tempo esgotado sem resposta",
        480 => "destino indisponível no momento",
        484 => "número incompleto",
        486 | 600 => "ocupado",
        487 => "cancelada antes de ser atendida",
        488 => "sem codec de áudio em comum",
        500 => "erro interno do servidor",
        502 => "erro na operadora ou no tronco",
        503 => "serviço indisponível, em geral tronco ou operadora sem circuito",
        504 => "o servidor não obteve resposta a tempo",
        603 => "recusada pelo destino",
        _ => return None,
    })
}

impl Describer {
    pub fn command(&mut self, cmd: &Command) -> Option<String> {
        let (id, what) = match cmd {
            Command::Call(target) => return Some(format!("Você ligou para {}", clean(target))),
            Command::Answer(id) => (id, "atender".to_string()),
            Command::Reject(id) => (id, "recusar".to_string()),
            Command::Busy(id) => (id, "responder ocupado (há outra chamada)".to_string()),
            Command::Hangup(id) => (id, "desligar".to_string()),
            Command::Hold(id) => (id, "colocar em espera".to_string()),
            Command::Resume(id) => (id, "retomar".to_string()),
            Command::Transfer(id, to) => (id, format!("transferir para {}", clean(to))),
            Command::TransferAttended(id, with) => {
                (id, format!("transferir para a chamada {with}"))
            }
            Command::Dtmf(id, _) => (id, "enviar tom do teclado".to_string()),
            _ => return None,
        };
        Some(format!("[chamada {id}] Comando: {what}"))
    }

    pub fn event(&mut self, ev: &BackendEvent) -> Option<String> {
        Some(match ev {
            BackendEvent::Started => "Sessão SIP iniciada".to_string(),
            BackendEvent::StartFailed(e) => format!("Falha ao iniciar a sessão SIP: {}", clean(e)),
            BackendEvent::CallPlaced { call_id, target } => {
                format!("[chamada {call_id}] Discando {}", clean(target))
            }
            BackendEvent::Error(e) => format!("Erro: {}", clean(e)),
            BackendEvent::RecordingStarted(id) => format!("[chamada {id}] Gravação iniciada"),
            BackendEvent::RecordingStopped { call_id, path } => format!(
                "[chamada {call_id}] Gravação salva em {}",
                clean(&path.display().to_string())
            ),
            BackendEvent::Sip(ev) => return self.sip(ev),
            _ => return None,
        })
    }

    fn sip(&mut self, ev: &Event) -> Option<String> {
        Some(match ev {
            Event::Registration {
                code,
                reason,
                registered,
                ..
            } => {
                if self.registration.replace((*code, *registered)) == Some((*code, *registered)) {
                    return None;
                }
                let what = match (registered, code) {
                    (true, _) => "Ramal registrado",
                    (false, 200) => "Registro cancelado",
                    _ => "Falha no registro",
                };
                format!("{what}: {code} {}", clean(reason))
            }
            Event::Reconnecting {
                attempt,
                in_secs,
                cause,
            } => {
                // O próximo resultado do registro é anotado mesmo se for igual ao anterior.
                self.registration = None;
                let why = match cause {
                    ReconnectCause::RegistrationLost => "registro perdido",
                    ReconnectCause::NetworkChanged => "a rede mudou",
                    ReconnectCause::Resumed => "o computador voltou da suspensão",
                };
                format!("Reconectando ({why}): tentativa {attempt} em {in_secs} s")
            }
            Event::IncomingCall { call_id, from, .. } => {
                format!("[chamada {call_id}] Chamada recebida de {}", clean(from))
            }
            Event::CallState {
                call_id,
                state,
                status_code,
                reason,
            } => return self.call_state(*call_id, *state, *status_code, &clean(reason)),
            Event::MediaState { call_id, status } => {
                let call = self.calls.entry(*call_id).or_default();
                if call.media.replace(*status) == Some(*status) {
                    return None;
                }
                let what = match status {
                    // A mídia abre entre o 200 e o fim da confirmação: aí já é atendida.
                    MediaStatus::Active
                        if matches!(
                            call.last,
                            Some((CallState::Calling | CallState::Early, _))
                        ) =>
                    {
                        "Áudio do servidor aberto antes do atendimento (toque ou gravação)"
                    }
                    MediaStatus::Active => "Áudio ativo",
                    MediaStatus::LocalHold => "Chamada em espera",
                    MediaStatus::RemoteHold => "O outro lado colocou a chamada em espera",
                    MediaStatus::Error => "Erro no áudio da chamada",
                    MediaStatus::None => return None,
                };
                format!("[chamada {call_id}] {what}")
            }
            Event::TransferStatus {
                call_id,
                code,
                text,
                ..
            } => format!("[chamada {call_id}] Transferência: {code} {}", clean(text)),
            Event::Dtmf { call_id, .. } => {
                format!("[chamada {call_id}] Tom do teclado recebido")
            }
            _ => return None,
        })
    }

    fn call_state(
        &mut self,
        id: CallId,
        state: CallState,
        code: u16,
        reason: &str,
    ) -> Option<String> {
        let call = self.calls.entry(id).or_default();
        if call.last.replace((state, code)) == Some((state, code)) {
            return None;
        }
        let sip = if code == 0 {
            String::new()
        } else {
            format!(" ({code} {reason})")
        };
        let what = match state {
            CallState::Null => return None,
            CallState::Calling => "Pedido enviado ao servidor".to_string(),
            CallState::Incoming => "Tocando aqui".to_string(),
            CallState::Early if code == 180 => format!("Destino tocando{sip}"),
            CallState::Early if code == 183 => format!(
                "O servidor está enviando áudio antes do atendimento: \
                 toque ou mensagem gravada do PBX/operadora{sip}"
            ),
            CallState::Early => format!("Chamada em andamento{sip}"),
            CallState::Connecting => format!("Atendida, conectando{sip}"),
            CallState::Confirmed => {
                call.answered.get_or_insert_with(Instant::now);
                "Conversa iniciada".to_string()
            }
            CallState::Disconnected => {
                let answered = call.answered;
                self.calls.remove(&id);
                match answered {
                    Some(at) => format!(
                        "Encerrada após {}{sip}",
                        crate::call_model::format_duration(at.elapsed())
                    ),
                    None => match explain(code) {
                        Some(why) => format!("Encerrada sem atendimento{sip}: {why}"),
                        None => format!("Encerrada sem atendimento{sip}"),
                    },
                }
            }
        };
        Some(format!("[chamada {id}] {what}"))
    }
}

/// Anexa uma linha ao arquivo (0600), girando-o quando passa de [`MAX_BYTES`].
fn append(path: &Path, line: &str) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if std::fs::metadata(path).is_ok_and(|m| m.len() >= MAX_BYTES) {
        std::fs::rename(path, old_path(path))?;
    }
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(format!("{line}\n").as_bytes())
}

fn old_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".1");
    PathBuf::from(name)
}

/// As últimas `max_lines` linhas do registro (incluindo o arquivo anterior). Vazio se ainda
/// não há registro. Faz E/S: não chamar na thread da interface.
pub fn read_tail(path: &Path, max_lines: usize) -> io::Result<String> {
    let mut text = String::new();
    for p in [old_path(path), path.to_path_buf()] {
        match std::fs::read(&p) {
            Ok(bytes) => text.push_str(&String::from_utf8_lossy(&bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    let lines: Vec<&str> = text.lines().collect();
    Ok(lines[lines.len().saturating_sub(max_lines)..].join("\n"))
}

/// Descreve e grava. Uma falha de disco nunca atrapalha as chamadas: a linha é perdida e o
/// aviso sai uma vez no stderr.
pub struct EventLog {
    config: EventLogConfig,
    describer: Describer,
    warned: bool,
}

impl EventLog {
    pub fn new(config: EventLogConfig) -> Self {
        EventLog {
            config,
            describer: Describer::default(),
            warned: false,
        }
    }

    pub fn command(&mut self, cmd: &Command) {
        if let Some(text) = self.describer.command(cmd) {
            self.write(&text);
        }
    }

    pub fn event(&mut self, ev: &BackendEvent) {
        if let Some(text) = self.describer.event(ev) {
            self.write(&text);
        }
    }

    pub fn write(&mut self, text: &str) {
        let line = format!("{}  {text}", (self.config.clock)());
        if let Err(e) = append(&self.config.path, &line) {
            if !self.warned {
                self.warned = true;
                eprintln!(
                    "aviso: não foi possível gravar {}: {e}",
                    self.config.path.display()
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(code: u16, state: CallState, reason: &str) -> BackendEvent {
        BackendEvent::Sip(Event::CallState {
            call_id: 0,
            state,
            status_code: code,
            reason: reason.into(),
        })
    }

    #[test]
    fn failed_call_with_pbx_message_is_explained() {
        let mut d = Describer::default();
        let early = d
            .event(&state(183, CallState::Early, "Session Progress"))
            .unwrap();
        assert!(early.contains("mensagem gravada"), "{early}");
        assert!(early.contains("183 Session Progress"), "{early}");
        let media = d
            .event(&BackendEvent::Sip(Event::MediaState {
                call_id: 0,
                status: MediaStatus::Active,
            }))
            .unwrap();
        assert!(media.contains("antes do atendimento"), "{media}");
        let end = d
            .event(&state(503, CallState::Disconnected, "Service Unavailable"))
            .unwrap();
        assert!(end.contains("sem atendimento (503 Service Unavailable): serviço"));
    }

    #[test]
    fn repeated_states_and_registrations_are_written_once() {
        let mut d = Describer::default();
        let ring = state(180, CallState::Early, "Ringing");
        assert!(d.event(&ring).is_some());
        assert!(d.event(&ring).is_none());
        let reg = BackendEvent::Sip(Event::Registration {
            acc_id: 0,
            code: 200,
            reason: "OK".into(),
            registered: true,
        });
        assert!(d.event(&reg).is_some());
        assert!(d.event(&reg).is_none());
        d.event(&BackendEvent::Sip(Event::Reconnecting {
            attempt: 1,
            in_secs: 2,
            cause: ReconnectCause::NetworkChanged,
        }));
        assert!(d.event(&reg).is_some());
    }

    #[test]
    fn answered_call_ends_with_duration() {
        let mut d = Describer::default();
        d.event(&state(200, CallState::Confirmed, "OK"));
        let end = d
            .event(&state(200, CallState::Disconnected, "Normal call clearing"))
            .unwrap();
        assert!(end.contains("Encerrada após 00:00"), "{end}");
    }

    #[test]
    fn audio_opened_by_the_answer_is_not_early_audio() {
        let mut d = Describer::default();
        d.event(&state(200, CallState::Connecting, "OK"));
        let media = d
            .event(&BackendEvent::Sip(Event::MediaState {
                call_id: 0,
                status: MediaStatus::Active,
            }))
            .unwrap();
        assert!(media.ends_with("Áudio ativo"), "{media}");
    }

    #[test]
    fn digits_are_never_written_and_network_text_cannot_forge_lines() {
        let mut d = Describer::default();
        let sent = d.command(&Command::Dtmf(0, "4321".into())).unwrap();
        assert!(!sent.contains("4321"));
        let got = d
            .event(&BackendEvent::Sip(Event::Dtmf {
                call_id: 0,
                digit: '7',
            }))
            .unwrap();
        assert!(!got.contains('7'));
        let from = d
            .event(&BackendEvent::Sip(Event::IncomingCall {
                call_id: 0,
                acc_id: 0,
                from: "x\r\n2026 linha falsa".into(),
            }))
            .unwrap();
        assert!(!from.contains(['\r', '\n']));
    }

    #[test]
    fn file_is_private_rotated_and_read_from_the_end() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("alolinux-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("eventos.log");
        assert_eq!(read_tail(&path, 10).unwrap(), "");
        append(&path, "primeira").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        append(&path, &"x".repeat(MAX_BYTES as usize)).unwrap();
        append(&path, "depois").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "depois\n");
        assert!(old_path(&path).exists());
        assert!(read_tail(&path, 1).unwrap() == "depois");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
