//! O que os plugins recebem. [`CallFeed`] é puro: deriva os eventos do [`CallModel`].
//!
//! Compatibilidade: acrescentar campos ou eventos não muda a versão (o plugin deve ignorar o
//! que não conhece); remover ou mudar o significado de um campo, sim.

use crate::call_model::{CallInfo, CallModel, Direction, Notice};
use crate::store::{HistoryEntry, Outcome};
use pjsua::CallId;
use serde::Serialize;
use std::collections::HashMap;
use std::time::Instant;

pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CallData {
    /// Identificador da chamada, o mesmo do começo ao fim.
    pub call_id: String,
    pub direction: Direction,
    /// Número/ramal do outro lado.
    pub number: String,
    /// Nome enviado pelo servidor (ou o próprio número).
    pub name: String,
    /// O nosso ramal.
    pub extension: String,
    /// Segundos desde 1970 (UTC).
    pub started_at: u64,
    /// `None` se não foi atendida (até agora).
    pub answered_at: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum PluginEvent {
    /// Primeira linha que o plugin recebe.
    Hello {
        protocol: u32,
        app_version: String,
    },
    /// Começou a tocar (recebida) ou a ser discada (feita).
    CallStarted(CallData),
    CallAnswered(CallData),
    CallEnded {
        #[serde(flatten)]
        call: CallData,
        ended_at: u64,
        /// Duração da conversa (0 se não foi atendida).
        duration_secs: u64,
        outcome: Outcome,
    },
}

impl PluginEvent {
    pub fn hello() -> PluginEvent {
        PluginEvent::Hello {
            protocol: PROTOCOL_VERSION,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
        }
    }

    /// Uma linha, com a quebra no fim.
    pub fn to_line(&self) -> String {
        let mut line = serde_json::to_string(self).expect("evento sempre vira JSON");
        line.push('\n');
        line
    }
}

#[derive(Debug)]
struct Tracked {
    data: CallData,
    connected_at: Option<Instant>,
}

/// Acompanha as chamadas do modelo e gera cada evento uma única vez.
#[derive(Debug, Default)]
pub struct CallFeed {
    calls: HashMap<CallId, Tracked>,
    sequence: u64,
}

impl CallFeed {
    fn start(&mut self, c: &CallInfo, extension: &str, when: u64) -> Tracked {
        self.sequence += 1;
        Tracked {
            data: CallData {
                call_id: format!("{when}-{}", self.sequence),
                direction: c.direction,
                number: c.number.clone(),
                name: c.peer.clone(),
                extension: extension.to_string(),
                started_at: when,
                answered_at: None,
            },
            connected_at: None,
        }
    }

    /// Chamar depois de cada [`CallModel::apply`], com os avisos que ele devolveu.
    /// `declined`: chamada recebida que o usuário recusou. `when`: agora, em segundos Unix.
    pub fn observe(
        &mut self,
        model: &CallModel,
        notices: &[Notice],
        declined: Option<CallId>,
        extension: &str,
        when: u64,
    ) -> Vec<PluginEvent> {
        let mut events = Vec::new();
        for c in &model.calls {
            if !self.calls.contains_key(&c.id) {
                // A discada pode aparecer antes de sabermos o número: espera.
                if c.number.is_empty() {
                    continue;
                }
                let tracked = self.start(c, extension, when);
                events.push(PluginEvent::CallStarted(tracked.data.clone()));
                self.calls.insert(c.id, tracked);
            }
            if let Some(t) = self.calls.get_mut(&c.id) {
                if t.connected_at.is_none() && c.connected_at.is_some() {
                    t.connected_at = c.connected_at;
                    t.data.answered_at = Some(when);
                    events.push(PluginEvent::CallAnswered(t.data.clone()));
                }
            }
        }
        for n in notices {
            let Notice::CallEnded {
                call_id,
                peer,
                number,
                direction,
                duration,
                ..
            } = n
            else {
                continue;
            };
            let tracked = match self.calls.remove(call_id) {
                Some(t) => t,
                // Acabou antes de ser anunciada: anuncia agora, para o par ficar completo.
                None if !number.is_empty() => {
                    let info = CallInfo {
                        id: *call_id,
                        direction: *direction,
                        peer: peer.clone(),
                        number: number.clone(),
                        state: pjsua::CallState::Disconnected,
                        connected_at: None,
                        on_hold: false,
                        remote_hold: false,
                        early_media: false,
                    };
                    let t = self.start(&info, extension, when);
                    events.push(PluginEvent::CallStarted(t.data.clone()));
                    t
                }
                None => continue,
            };
            let Some(entry) = HistoryEntry::from_notice(n, declined == Some(*call_id), when) else {
                continue;
            };
            events.push(PluginEvent::CallEnded {
                call: tracked.data,
                ended_at: when,
                duration_secs: duration.map_or(0, |d| d.as_secs()),
                outcome: entry.outcome,
            });
        }
        events
    }

    /// Encerra o que estiver aberto (o programa vai sair e o fim não chegaria pelo modelo).
    pub fn finish_all(&mut self, now: Instant, when: u64) -> Vec<PluginEvent> {
        let mut open: Vec<_> = self.calls.drain().collect();
        open.sort_by_key(|(id, _)| *id);
        open.into_iter()
            .map(|(_, t)| PluginEvent::CallEnded {
                duration_secs: t
                    .connected_at
                    .map_or(0, |c| now.saturating_duration_since(c).as_secs()),
                outcome: match (t.connected_at, t.data.direction) {
                    (Some(_), _) => Outcome::Answered,
                    (None, Direction::Incoming) => Outcome::Missed,
                    (None, Direction::Outgoing) => Outcome::Unanswered,
                },
                ended_at: when,
                call: t.data,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::BackendEvent;
    use pjsua::{CallState, Event};
    use std::time::Duration;

    struct Sim {
        model: CallModel,
        feed: CallFeed,
        start: Instant,
    }

    impl Sim {
        fn new() -> Sim {
            Sim {
                model: CallModel::new(),
                feed: CallFeed::default(),
                start: Instant::now(),
            }
        }

        fn step(&mut self, secs: u64, ev: BackendEvent) -> Vec<PluginEvent> {
            let notices = self
                .model
                .apply(&ev, self.start + Duration::from_secs(secs));
            self.feed
                .observe(&self.model, &notices, None, "1001", 1000 + secs)
        }
    }

    fn state(call_id: CallId, state: CallState) -> BackendEvent {
        BackendEvent::Sip(Event::CallState {
            call_id,
            state,
            status_code: 200,
            reason: String::new(),
        })
    }

    fn incoming(call_id: CallId) -> BackendEvent {
        BackendEvent::Sip(Event::IncomingCall {
            call_id,
            acc_id: 0,
            from: "\"Maria\" <sip:1002@pbx>".into(),
        })
    }

    #[test]
    fn answered_incoming_call_reports_three_events_once() {
        let mut s = Sim::new();
        let started = s.step(0, incoming(0));
        let [PluginEvent::CallStarted(c)] = started.as_slice() else {
            panic!("{started:?}");
        };
        assert_eq!(
            (c.number.as_str(), c.name.as_str(), c.extension.as_str()),
            ("1002", "Maria", "1001")
        );
        let id = c.call_id.clone();
        assert!(s.step(1, state(0, CallState::Early)).is_empty());
        let answered = s.step(5, state(0, CallState::Confirmed));
        let [PluginEvent::CallAnswered(c)] = answered.as_slice() else {
            panic!("{answered:?}");
        };
        assert_eq!(c.answered_at, Some(1005));
        assert!(s.step(6, state(0, CallState::Confirmed)).is_empty());
        let ended = s.step(70, state(0, CallState::Disconnected));
        let [PluginEvent::CallEnded {
            call,
            ended_at,
            duration_secs,
            outcome,
        }] = ended.as_slice()
        else {
            panic!("{ended:?}");
        };
        assert_eq!(call.call_id, id);
        assert_eq!(
            (*ended_at, *duration_secs, *outcome),
            (1070, 65, Outcome::Answered)
        );
    }

    #[test]
    fn outgoing_waits_for_the_number_and_reused_ids_are_new_calls() {
        let mut s = Sim::new();
        assert!(s.step(0, state(0, CallState::Calling)).is_empty());
        let first = s.step(
            0,
            BackendEvent::CallPlaced {
                call_id: 0,
                target: "600".into(),
            },
        );
        let [PluginEvent::CallStarted(a)] = first.as_slice() else {
            panic!("{first:?}");
        };
        assert_eq!(
            (a.number.as_str(), a.direction),
            ("600", Direction::Outgoing)
        );
        let ended = s.step(3, state(0, CallState::Disconnected));
        assert!(matches!(
            ended.as_slice(),
            [PluginEvent::CallEnded {
                outcome: Outcome::Unanswered,
                duration_secs: 0,
                ..
            }]
        ));
        // O pjsua reaproveita o mesmo número de chamada.
        let second = s.step(3, incoming(0));
        let [PluginEvent::CallStarted(b)] = second.as_slice() else {
            panic!("{second:?}");
        };
        assert_ne!(a.call_id, b.call_id);
    }

    #[test]
    fn declined_and_open_calls() {
        let mut s = Sim::new();
        s.step(0, incoming(0));
        let notices = s.model.apply(&state(0, CallState::Disconnected), s.start);
        let events = s.feed.observe(&s.model, &notices, Some(0), "1001", 1001);
        assert!(matches!(
            events.as_slice(),
            [PluginEvent::CallEnded {
                outcome: Outcome::Rejected,
                ..
            }]
        ));

        s.step(2, incoming(1));
        s.step(4, state(1, CallState::Confirmed));
        let open = s.feed.finish_all(s.start + Duration::from_secs(14), 1014);
        assert!(matches!(
            open.as_slice(),
            [PluginEvent::CallEnded {
                outcome: Outcome::Answered,
                duration_secs: 10,
                ..
            }]
        ));
        assert!(s.feed.finish_all(s.start, 1015).is_empty());
    }

    #[test]
    fn json_lines_are_flat() {
        let mut s = Sim::new();
        s.step(0, incoming(0));
        let ended = s.step(1, state(0, CallState::Disconnected));
        assert_eq!(
            ended[0].to_line(),
            "{\"event\":\"call_ended\",\"call_id\":\"1000-1\",\"direction\":\"incoming\",\
             \"number\":\"1002\",\"name\":\"Maria\",\"extension\":\"1001\",\"started_at\":1000,\
             \"answered_at\":null,\"ended_at\":1001,\"duration_secs\":0,\"outcome\":\"missed\"}\n"
        );
        assert!(PluginEvent::hello()
            .to_line()
            .starts_with("{\"event\":\"hello\",\"protocol\":1,"));
    }
}
