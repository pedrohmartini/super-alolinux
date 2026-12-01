//! Processos dos plugins. Uma thread gerente faz todo o disco e cuida dos processos; quem usa
//! só envia pedidos (sem bloquear) e recebe [`PluginUpdate`]. Cada plugin tem uma fila
//! limitada e uma thread que escreve na entrada dele: se travar, perde eventos sozinho.

use super::{Manifest, PluginDirs, PluginEvent};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, sync_channel, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Eventos que esperam um plugin lento antes de começarem a ser descartados.
pub const QUEUE_LEN: usize = 256;
/// Tempo para o plugin sair depois que a entrada dele é fechada; depois é morto.
const STOP_TIMEOUT: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginStatus {
    Disabled,
    Running,
    /// Ligado, mas não está rodando (manifesto ruim, não iniciou ou encerrou sozinho).
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    /// Escolha do usuário (pode estar ligado e com falha).
    pub enabled: bool,
    pub status: PluginStatus,
    pub log: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginUpdate {
    /// Lista completa, a cada mudança e depois de [`PluginHost::refresh`].
    List(Vec<PluginInfo>),
    Error(String),
}

enum Msg {
    Event(PluginEvent),
    Refresh,
    Install(PathBuf),
    Remove(String),
    SetEnabled(String, bool),
    Shutdown,
}

pub struct PluginHost {
    tx: Sender<Msg>,
    join: Option<JoinHandle<()>>,
}

impl PluginHost {
    /// Inicia os plugins ligados. `on_update` roda na thread gerente: deve só repassar.
    pub fn spawn(dirs: PluginDirs, on_update: impl Fn(PluginUpdate) + Send + 'static) -> Self {
        let (tx, rx) = channel();
        let join = std::thread::Builder::new()
            .name("alolinux-plugins".into())
            .spawn(move || {
                Manager {
                    dirs,
                    running: BTreeMap::new(),
                    failed: BTreeMap::new(),
                    stopping: Vec::new(),
                    on_update: Box::new(on_update),
                }
                .run(rx)
            })
            .expect("criar thread dos plugins");
        PluginHost {
            tx,
            join: Some(join),
        }
    }

    pub fn send(&self, event: PluginEvent) {
        let _ = self.tx.send(Msg::Event(event));
    }

    /// Relê a pasta de plugins e publica a lista.
    pub fn refresh(&self) {
        let _ = self.tx.send(Msg::Refresh);
    }

    pub fn install(&self, source: PathBuf) {
        let _ = self.tx.send(Msg::Install(source));
    }

    pub fn remove(&self, id: &str) {
        let _ = self.tx.send(Msg::Remove(id.to_string()));
    }

    pub fn set_enabled(&self, id: &str, on: bool) {
        let _ = self.tx.send(Msg::SetEnabled(id.to_string(), on));
    }
}

impl Drop for PluginHost {
    /// Entrega o que está na fila e encerra os plugins (no máximo uns segundos).
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Shutdown);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

struct Running {
    child: Child,
    queue: SyncSender<String>,
}

impl Running {
    /// Fecha a entrada (depois do que está na fila) e espera sair, em outra thread.
    fn stop(self) -> JoinHandle<()> {
        let Running { mut child, queue } = self;
        drop(queue);
        std::thread::spawn(move || {
            let deadline = Instant::now() + STOP_TIMEOUT;
            while Instant::now() < deadline {
                if !matches!(child.try_wait(), Ok(None)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = child.kill();
            let _ = child.wait();
        })
    }
}

struct Manager {
    dirs: PluginDirs,
    running: BTreeMap<String, Running>,
    failed: BTreeMap<String, String>,
    stopping: Vec<JoinHandle<()>>,
    on_update: Box<dyn Fn(PluginUpdate) + Send>,
}

impl Manager {
    fn run(mut self, rx: Receiver<Msg>) {
        let enabled = self.dirs.enabled();
        for (id, manifest) in self.dirs.scan() {
            if enabled.contains(&id) {
                self.start(&id, manifest);
            }
        }
        self.publish();
        loop {
            match rx.recv_timeout(POLL) {
                Ok(Msg::Shutdown) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(Msg::Event(event)) => {
                    let line = event.to_line();
                    for r in self.running.values() {
                        // Fila cheia (plugin travado): o evento se perde para ele.
                        let _ = r.queue.try_send(line.clone());
                    }
                }
                Ok(Msg::Refresh) => self.publish(),
                Ok(Msg::Install(source)) => {
                    if let Err(e) = self.dirs.install(&source) {
                        self.error(format!("Não foi possível adicionar o plugin: {e}"));
                    }
                    self.publish();
                }
                Ok(Msg::Remove(id)) => {
                    self.stop(&id);
                    if let Err(e) = self.dirs.remove(&id) {
                        self.error(format!("Não foi possível remover o plugin: {e}"));
                    }
                    self.publish();
                }
                Ok(Msg::SetEnabled(id, on)) => {
                    self.set_enabled(&id, on);
                    self.publish();
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            self.reap();
        }
        let stops: Vec<_> = std::mem::take(&mut self.running)
            .into_values()
            .map(Running::stop)
            .collect();
        for handle in self.stopping.drain(..).chain(stops) {
            let _ = handle.join();
        }
    }

    fn set_enabled(&mut self, id: &str, on: bool) {
        let Some((_, manifest)) = self.dirs.scan().into_iter().find(|(i, _)| i == id) else {
            self.error(format!("Plugin \"{id}\" não encontrado"));
            return;
        };
        if let Err(e) = self.dirs.set_enabled(id, on) {
            self.error(format!("Não foi possível gravar a escolha: {e}"));
            return;
        }
        if !on {
            self.stop(id);
        } else if !self.running.contains_key(id) {
            self.start(id, manifest);
        }
    }

    fn start(&mut self, id: &str, manifest: Result<Manifest, String>) {
        self.failed.remove(id);
        match manifest.and_then(|m| self.launch(id, &m)) {
            Ok(r) => {
                let _ = r.queue.try_send(PluginEvent::hello().to_line());
                self.running.insert(id.to_string(), r);
            }
            Err(e) => {
                self.failed.insert(id.to_string(), e);
            }
        }
    }

    fn launch(&self, id: &str, m: &Manifest) -> Result<Running, String> {
        let dir = self.dirs.installed().join(id);
        let data = self.dirs.data(id);
        let log = self.dirs.log(id);
        let fail = |e: std::io::Error| format!("não iniciou: {e}");
        std::fs::create_dir_all(&data).map_err(fail)?;
        std::fs::create_dir_all(log.parent().expect("log fica numa pasta")).map_err(fail)?;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
        let out = opts.open(&log).map_err(fail)?;
        let err = out.try_clone().map_err(fail)?;
        let mut command = Command::new(dir.join(&m.command));
        command
            .args(&m.args)
            .current_dir(&dir)
            // A senha do ramal nunca vai para um plugin.
            .env_remove("ALOLINUX_PASSWORD")
            .env("ALOLINUX_PLUGIN_DATA_DIR", &data)
            .stdin(Stdio::piped())
            .stdout(out)
            .stderr(err);
        let mut tries = 0;
        let mut child = loop {
            match command.spawn() {
                // Arquivo recém-copiado ainda aberto para escrita (ETXTBSY): tenta de novo.
                Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && tries < 20 => {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(10));
                }
                other => break other.map_err(fail)?,
            }
        };
        let mut stdin = child.stdin.take().expect("entrada pedida acima");
        let (queue, lines) = sync_channel::<String>(QUEUE_LEN);
        std::thread::spawn(move || {
            for line in lines {
                if stdin.write_all(line.as_bytes()).is_err() {
                    break;
                }
            }
        });
        Ok(Running { child, queue })
    }

    fn stop(&mut self, id: &str) {
        self.failed.remove(id);
        if let Some(r) = self.running.remove(id) {
            self.stopping.push(r.stop());
        }
    }

    /// Percebe quem encerrou sozinho. Não reinicia: o usuário desliga e liga de novo.
    fn reap(&mut self) {
        self.stopping.retain(|h| !h.is_finished());
        let ended: Vec<(String, String)> = self
            .running
            .iter_mut()
            .filter_map(|(id, r)| match r.child.try_wait() {
                Ok(None) => None,
                Ok(Some(status)) => Some((id.clone(), format!("encerrou sozinho ({status})"))),
                Err(e) => Some((id.clone(), e.to_string())),
            })
            .collect();
        if ended.is_empty() {
            return;
        }
        for (id, why) in ended {
            self.running.remove(&id);
            self.failed.insert(id, why);
        }
        self.publish();
    }

    fn publish(&self) {
        let enabled = self.dirs.enabled();
        let list = self
            .dirs
            .scan()
            .into_iter()
            .map(|(id, manifest)| {
                let on = enabled.contains(&id);
                let status = if self.running.contains_key(&id) {
                    PluginStatus::Running
                } else if let Some(why) = self.failed.get(&id) {
                    PluginStatus::Failed(why.clone())
                } else if let Err(why) = &manifest {
                    PluginStatus::Failed(why.clone())
                } else {
                    PluginStatus::Disabled
                };
                let m = manifest.ok();
                PluginInfo {
                    name: m.as_ref().map_or_else(|| id.clone(), |m| m.name.clone()),
                    version: m.as_ref().map(|m| m.version.clone()).unwrap_or_default(),
                    description: m.map(|m| m.description).unwrap_or_default(),
                    enabled: on,
                    status,
                    log: self.dirs.log(&id),
                    id,
                }
            })
            .collect();
        (self.on_update)(PluginUpdate::List(list));
    }

    fn error(&self, text: String) {
        (self.on_update)(PluginUpdate::Error(text));
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::{plugin, Tmp};
    use super::*;
    use std::path::Path;

    fn host(dirs: &PluginDirs) -> (PluginHost, Receiver<PluginUpdate>) {
        let (tx, rx) = channel();
        let host = PluginHost::spawn(dirs.clone(), move |u| {
            let _ = tx.send(u);
        });
        (host, rx)
    }

    fn wait_for(
        rx: &Receiver<PluginUpdate>,
        what: &str,
        ok: impl Fn(&PluginUpdate) -> bool,
    ) -> PluginUpdate {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let update = rx.recv_timeout(left).unwrap_or_else(|_| panic!("{what}"));
            if ok(&update) {
                return update;
            }
        }
    }

    fn status_is(u: &PluginUpdate, wanted: impl Fn(&PluginStatus) -> bool) -> bool {
        matches!(u, PluginUpdate::List(l) if l.len() == 1 && wanted(&l[0].status))
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap_or_default()
    }

    const RECORD: &str = "env > \"$ALOLINUX_PLUGIN_DATA_DIR/env\"\n\
                          cat >> \"$ALOLINUX_PLUGIN_DATA_DIR/linhas\"";

    #[test]
    fn delivers_events_only_while_enabled() {
        let tmp = Tmp::new("deliver");
        let dirs = PluginDirs::new(tmp.0.join("dados"));
        let source = plugin(&tmp.0, "grava", RECORD);
        let (host, rx) = host(&dirs);
        host.install(source);
        wait_for(&rx, "instalado desligado", |u| {
            status_is(u, |s| *s == PluginStatus::Disabled)
        });
        host.send(PluginEvent::hello()); // desligado: não recebe
        host.set_enabled("grava", true);
        wait_for(&rx, "rodando", |u| {
            status_is(u, |s| *s == PluginStatus::Running)
        });
        host.send(PluginEvent::Hello {
            protocol: 1,
            app_version: "teste".into(),
        });
        drop(host); // encerra entregando o que está na fila
        let lines = read(&dirs.data("grava").join("linhas"));
        assert_eq!(lines.lines().count(), 2, "{lines}");
        assert!(lines.lines().last().unwrap().contains("\"teste\""));
        assert!(!read(&dirs.data("grava").join("env")).contains("ALOLINUX_PASSWORD="));
    }

    #[test]
    fn enabled_plugins_start_with_the_program_and_can_be_removed() {
        let tmp = Tmp::new("restart");
        let dirs = PluginDirs::new(tmp.0.join("dados"));
        dirs.install(&plugin(&tmp.0, "grava", RECORD)).unwrap();
        dirs.set_enabled("grava", true).unwrap();
        let (host, rx) = host(&dirs);
        wait_for(&rx, "rodando", |u| {
            status_is(u, |s| *s == PluginStatus::Running)
        });
        host.remove("grava");
        wait_for(
            &rx,
            "lista vazia",
            |u| matches!(u, PluginUpdate::List(l) if l.is_empty()),
        );
        assert!(!dirs.installed().join("grava").exists());
    }

    #[test]
    fn reports_a_plugin_that_exits_and_logs_its_output() {
        let tmp = Tmp::new("exit");
        let dirs = PluginDirs::new(tmp.0.join("dados"));
        dirs.install(&plugin(&tmp.0, "quebra", "echo deu ruim >&2; exit 3"))
            .unwrap();
        let (host, rx) = host(&dirs);
        host.set_enabled("quebra", true);
        wait_for(&rx, "falha", |u| {
            status_is(
                u,
                |s| matches!(s, PluginStatus::Failed(w) if w.contains('3')),
            )
        });
        assert!(read(&dirs.log("quebra")).contains("deu ruim"));
        assert!(dirs.enabled().contains("quebra"), "a escolha continua");
    }

    #[test]
    fn a_stuck_plugin_never_blocks_the_caller_or_the_exit() {
        let tmp = Tmp::new("stuck");
        let dirs = PluginDirs::new(tmp.0.join("dados"));
        dirs.install(&plugin(&tmp.0, "trava", "exec sleep 60"))
            .unwrap();
        dirs.set_enabled("trava", true).unwrap();
        let (host, rx) = host(&dirs);
        wait_for(&rx, "rodando", |u| {
            status_is(u, |s| *s == PluginStatus::Running)
        });
        let big = PluginEvent::Hello {
            protocol: 1,
            app_version: "x".repeat(4096),
        };
        let before = Instant::now();
        for _ in 0..(QUEUE_LEN * 3) {
            host.send(big.clone());
        }
        host.refresh();
        wait_for(&rx, "gerente respondendo", |u| {
            status_is(u, |s| *s == PluginStatus::Running)
        });
        assert!(before.elapsed() < Duration::from_secs(5));
        let before = Instant::now();
        drop(host);
        assert!(before.elapsed() < STOP_TIMEOUT + Duration::from_secs(3));
    }

    #[test]
    fn missing_executable_permission_is_a_failure_not_a_crash() {
        let tmp = Tmp::new("noexec");
        let dirs = PluginDirs::new(tmp.0.join("dados"));
        let source = plugin(&tmp.0, "sem-x", "cat");
        std::fs::set_permissions(
            source.join("run.sh"),
            std::os::unix::fs::PermissionsExt::from_mode(0o644),
        )
        .unwrap();
        dirs.install(&source).unwrap();
        let (host, rx) = host(&dirs);
        host.set_enabled("sem-x", true);
        wait_for(&rx, "falha", |u| {
            status_is(
                u,
                |s| matches!(s, PluginStatus::Failed(w) if w.contains("não iniciou")),
            )
        });
    }
}
