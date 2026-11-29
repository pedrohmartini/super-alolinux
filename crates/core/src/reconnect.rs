//! Reconexão automática: quando tentar registrar de novo, e como notar que a rede mudou.
//!
//! Duas partes separadas de propósito:
//! - [`Reconnect`]: a política (espera crescente, sem insistir em senha errada). Pura: o
//!   relógio entra como argumento, então é testada sem rede e sem esperar.
//! - [`NetWatch`]: o vigia (suspensão do computador, troca de IP, rede que cai e volta).
//!   A decisão é pura ([`slept`], [`network_came_up`]); só as sondas tocam o sistema.

use std::net::{IpAddr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant, SystemTime};

/// Espera antes de cada nova tentativa (a última se repete).
pub const BACKOFF_SECS: [u64; 6] = [2, 5, 10, 20, 30, 60];

/// Se o resultado de uma tentativa nunca chegar, tenta de novo depois deste tempo.
const ATTEMPT_TIMEOUT: Duration = Duration::from_secs(45);

/// Quanto o relógio de parede pode andar a mais que o monotônico antes de contarmos uma
/// suspensão (o monotônico do Linux não conta o tempo suspenso).
pub const SUSPEND_GAP: Duration = Duration::from_secs(10);

/// Respostas em que insistir só piora: senha errada ou ramal inexistente. Repetir isso aciona
/// o fail2ban do FreePBX e bloqueia o IP de todo mundo atrás do mesmo NAT.
pub fn is_permanent(code: u16) -> bool {
    matches!(code, 401 | 403 | 404)
}

#[derive(Debug)]
pub struct Reconnect {
    /// Tentativas feitas desde a última vez que estivemos registrados.
    attempt: u32,
    next_try: Option<Instant>,
    permanent: bool,
    /// 0.0..=1.0: espalha as tentativas de vários clientes quando o servidor volta.
    jitter: f64,
}

impl Reconnect {
    pub fn new(jitter: f64) -> Self {
        Reconnect {
            attempt: 0,
            next_try: None,
            permanent: false,
            jitter: jitter.clamp(0.0, 1.0),
        }
    }

    fn delay(&self, attempt: u32) -> Duration {
        let base = BACKOFF_SECS[(attempt as usize).min(BACKOFF_SECS.len() - 1)];
        Duration::from_secs_f64(base as f64 * (1.0 + 0.25 * self.jitter))
    }

    /// Resultado de um REGISTER. Devolve `(próxima tentativa, espera em segundos)` quando
    /// agendou uma nova tentativa.
    pub fn on_registration(
        &mut self,
        now: Instant,
        registered: bool,
        code: u16,
    ) -> Option<(u32, u32)> {
        if registered {
            *self = Reconnect::new(self.jitter);
            return None;
        }
        // 2xx sem estar registrado = cancelamento do registro (ao sair): não é falha.
        if (200..300).contains(&code) {
            return None;
        }
        if is_permanent(code) {
            self.permanent = true;
            self.next_try = None;
            return None;
        }
        let wait = self.delay(self.attempt);
        self.next_try = Some(now + wait);
        Some((self.attempt + 1, wait.as_secs().max(1) as u32))
    }

    /// A rede mudou ou o computador acordou: registra já, recomeçando a contagem.
    /// Não faz nada se o servidor recusou as credenciais. Devolve se agendou.
    pub fn trigger(&mut self, now: Instant) -> bool {
        if self.permanent {
            return false;
        }
        self.attempt = 0;
        self.next_try = Some(now);
        true
    }

    /// Chamada periodicamente. Devolve o número da tentativa que deve ser feita agora.
    pub fn poll(&mut self, now: Instant) -> Option<u32> {
        match self.next_try {
            Some(t) if now >= t => {
                self.attempt += 1;
                // Se o resultado não chegar, não ficamos parados nem martelamos o servidor.
                self.next_try = Some(now + ATTEMPT_TIMEOUT);
                Some(self.attempt)
            }
            _ => None,
        }
    }

    pub fn gave_up(&self) -> bool {
        self.permanent
    }
}

/// O relógio de parede andou bem mais que o monotônico? Então o computador esteve suspenso
/// (ou alguém mexeu na hora; registrar de novo à toa é inofensivo).
pub fn slept(prev_wall: SystemTime, prev_mono: Instant, wall: SystemTime, mono: Instant) -> bool {
    let wall_d = wall.duration_since(prev_wall).unwrap_or_default();
    let mono_d = mono.saturating_duration_since(prev_mono);
    wall_d > mono_d + SUSPEND_GAP
}

/// A rede "voltou ou mudou"? Só conta quando agora há rota, e ela é diferente da anterior
/// (inclusive de "sem rota"). Cair, sozinho, não dispara nada: não há para onde registrar.
pub fn network_came_up(prev: Option<IpAddr>, now: Option<IpAddr>) -> bool {
    now.is_some() && prev != now
}

/// Endereço local que o sistema usaria para falar com `dest` (sem enviar nada). `None` = sem rota.
fn local_ip_toward(dest: SocketAddr) -> Option<IpAddr> {
    let bind = if dest.is_ipv4() {
        "0.0.0.0:0"
    } else {
        "[::]:0"
    };
    let sock = UdpSocket::bind(bind).ok()?;
    sock.connect(dest).ok()?;
    Some(sock.local_addr().ok()?.ip())
}

/// `host`, `host:porta` ou IP → endereço. Resolve nomes pelo DNS (pode demorar sem rede).
fn resolve(server: &str) -> Option<SocketAddr> {
    if let Ok(sa) = server.parse::<SocketAddr>() {
        return Some(sa);
    }
    if let Ok(ip) = server.parse::<IpAddr>() {
        return Some(SocketAddr::new(ip, 5060));
    }
    let (host, port) = match server.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => {
            (h, p.parse().ok()?)
        }
        _ => (server, 5060),
    };
    (host, port).to_socket_addrs().ok()?.next()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetEvent {
    /// O computador voltou da suspensão.
    Resumed,
    /// O IP mudou, ou a rede voltou depois de cair.
    Changed,
}

/// Vigia suspensão e mudanças de rede olhando só o sistema (sem NetworkManager nem D-Bus).
pub struct NetWatch {
    server: String,
    addr: Option<SocketAddr>,
    last_ip: Option<IpAddr>,
    last_wall: SystemTime,
    last_mono: Instant,
}

impl NetWatch {
    pub fn new(server: &str) -> Self {
        let addr = resolve(server);
        NetWatch {
            server: server.to_string(),
            last_ip: addr.and_then(local_ip_toward),
            addr,
            last_wall: SystemTime::now(),
            last_mono: Instant::now(),
        }
    }

    /// Chamada a cada poucos segundos. O nome do servidor só é resolvido de novo depois de
    /// uma suspensão ou troca de rede (com a rede fora, o DNS demoraria e travaria o vigia).
    pub fn check(&mut self) -> Option<NetEvent> {
        let (wall, mono) = (SystemTime::now(), Instant::now());
        let resumed = slept(self.last_wall, self.last_mono, wall, mono);
        self.last_wall = wall;
        self.last_mono = mono;

        let mut ip = self.addr.and_then(local_ip_toward);
        let changed = network_came_up(self.last_ip, ip);
        if resumed || changed {
            // A rede pode ter outro DNS/rota agora.
            if let Some(a) = resolve(&self.server) {
                self.addr = Some(a);
                ip = local_ip_toward(a);
            }
        }
        self.last_ip = ip;
        if resumed {
            Some(NetEvent::Resumed)
        } else if changed {
            Some(NetEvent::Changed)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn backoff_grows_and_caps() {
        let t0 = Instant::now();
        let mut r = Reconnect::new(0.0);
        let mut now = t0;
        let mut waits = Vec::new();
        for _ in 0..9 {
            let (_, w) = r.on_registration(now, false, 503).unwrap();
            waits.push(w);
            now += secs(w as u64);
            assert!(r.poll(now).is_some(), "devia tentar depois de {w}s");
        }
        assert_eq!(waits, [2, 5, 10, 20, 30, 60, 60, 60, 60]);
    }

    #[test]
    fn does_not_retry_before_the_wait_is_over() {
        let t0 = Instant::now();
        let mut r = Reconnect::new(0.0);
        assert_eq!(r.on_registration(t0, false, 503), Some((1, 2)));
        assert_eq!(r.poll(t0), None);
        assert_eq!(r.poll(t0 + secs(1)), None);
        assert_eq!(r.poll(t0 + secs(2)), Some(1));
        // depois de disparar, não dispara de novo sozinho enquanto espera a resposta
        assert_eq!(r.poll(t0 + secs(3)), None);
        assert_eq!(r.poll(t0 + secs(40)), None);
        // se a resposta nunca vier, tenta de novo (e conta a tentativa)
        assert_eq!(r.poll(t0 + secs(2 + 45)), Some(2));
    }

    #[test]
    fn success_resets_everything() {
        let t0 = Instant::now();
        let mut r = Reconnect::new(0.0);
        r.on_registration(t0, false, 503);
        r.poll(t0 + secs(2));
        r.on_registration(t0 + secs(3), false, 503);
        assert!(r.on_registration(t0 + secs(4), true, 200).is_none());
        assert_eq!(r.poll(t0 + secs(1000)), None);
        // a falha seguinte volta a esperar 2 s, não 10
        assert_eq!(r.on_registration(t0 + secs(2000), false, 503), Some((1, 2)));
    }

    #[test]
    fn never_hammers_a_server_that_refused_the_credentials() {
        let t0 = Instant::now();
        for code in [401, 403, 404] {
            let mut r = Reconnect::new(0.0);
            assert_eq!(r.on_registration(t0, false, code), None, "{code}");
            assert!(r.gave_up());
            assert_eq!(r.poll(t0 + secs(10_000)), None, "{code}");
            // nem a rede voltando reabre a porta (cada tentativa conta para o fail2ban)
            assert!(!r.trigger(t0 + secs(20)), "{code}");
            assert_eq!(r.poll(t0 + secs(10_000)), None, "{code}");
        }
    }

    #[test]
    fn unregistering_on_exit_is_not_a_failure() {
        let mut r = Reconnect::new(0.0);
        assert_eq!(r.on_registration(Instant::now(), false, 200), None);
        assert_eq!(r.poll(Instant::now() + secs(1000)), None);
    }

    #[test]
    fn trigger_registers_now_and_restarts_the_count() {
        let t0 = Instant::now();
        let mut r = Reconnect::new(0.0);
        // já tinha falhado várias vezes (espera longa)...
        for i in 0..5 {
            r.on_registration(t0, false, 503);
            r.poll(t0 + secs(100 * (i + 1)));
        }
        // ...mas a rede voltou: tenta já, e a próxima espera volta a ser curta
        let now = t0 + secs(1000);
        assert!(r.trigger(now));
        assert_eq!(r.poll(now), Some(1));
        assert_eq!(r.on_registration(now, false, 503), Some((2, 5)));
    }

    #[test]
    fn trigger_while_registered_refreshes_the_registration() {
        // acordou da suspensão com o registro "ok" (mas a conexão/NAT podem estar mortos)
        let t0 = Instant::now();
        let mut r = Reconnect::new(0.0);
        r.on_registration(t0, true, 200);
        assert!(r.trigger(t0));
        assert_eq!(r.poll(t0), Some(1));
    }

    #[test]
    fn jitter_spreads_clients_but_stays_bounded() {
        let t0 = Instant::now();
        let w = |j| Reconnect::new(j).on_registration(t0, false, 503).unwrap().1;
        assert_eq!(w(0.0), 2);
        assert!(w(1.0) >= w(0.0) && w(1.0) <= 3);
        let mut long = Reconnect::new(1.0);
        long.attempt = 99;
        assert!(long.on_registration(t0, false, 503).unwrap().1 <= 75);
    }

    #[test]
    fn suspend_is_a_wall_clock_jump_over_the_monotonic_one() {
        let (w0, m0) = (SystemTime::now(), Instant::now());
        // 5 s normais
        assert!(!slept(w0, m0, w0 + secs(5), m0 + secs(5)));
        // o relógio de parede andou 1 h e o monotônico 3 s: dormiu
        assert!(slept(w0, m0, w0 + secs(3600), m0 + secs(3)));
        // pequena diferença (ajuste do NTP) não conta
        assert!(!slept(w0, m0, w0 + secs(8), m0 + secs(3)));
        // relógio voltou para trás: não é suspensão
        assert!(!slept(w0 + secs(100), m0, w0, m0 + secs(3)));
    }

    #[test]
    fn network_events() {
        let a: Option<IpAddr> = Some("192.168.0.10".parse().unwrap());
        let b: Option<IpAddr> = Some("10.0.0.5".parse().unwrap());
        assert!(!network_came_up(a, a), "mesmo IP: nada mudou");
        assert!(network_came_up(a, b), "IP novo");
        assert!(network_came_up(None, a), "rede voltou");
        assert!(
            !network_came_up(a, None),
            "caiu: não há para onde registrar ainda"
        );
        assert!(!network_came_up(None, None));
    }

    #[test]
    fn server_forms_resolve() {
        assert_eq!(
            resolve("127.0.0.1"),
            Some("127.0.0.1:5060".parse().unwrap())
        );
        assert_eq!(
            resolve("127.0.0.1:5070"),
            Some("127.0.0.1:5070".parse().unwrap())
        );
        assert!(resolve("localhost:5060").is_some());
        assert_eq!(resolve("[::1]:5061"), Some("[::1]:5061".parse().unwrap()));
    }

    #[test]
    fn loopback_has_a_local_route() {
        assert!(local_ip_toward("127.0.0.1:5060".parse().unwrap()).is_some());
    }
}
