//! Qualidade de uma chamada, calculada a partir das estatísticas RTCP do pjsua.
//!
//! Estado puro (sem relógio nem rede): recebe leituras de [`CallStats`] e guarda o histórico,
//! a situação atual e o resumo. A janela só desenha o que este módulo informa.
//!
//! A nota segue o modelo E da ITU-T G.107 simplificado (fator R → MOS), com atraso e perda
//! de pacotes como únicas entradas. É uma estimativa para o usuário entender "está bom ou
//! ruim", não uma medição de laboratório; a mesma conta vale para todos os codecs (o Opus
//! tolera mais perda que o G.711, então para ele a nota é conservadora).

use pjsua::CallStats;
use std::collections::VecDeque;

/// Intervalo entre duas leituras, em segundos.
pub const SAMPLE_INTERVAL_SECS: u64 = 2;
/// Pontos guardados para o gráfico: os últimos 5 minutos.
pub const MAX_POINTS: usize = 150;
/// Pontos considerados na situação atual: os últimos 30 segundos.
const RECENT_POINTS: usize = 15;
/// Atraso fixo estimado: codificação, empacotamento e placa de som, em ms.
const FIXED_DELAY_MS: f64 = 40.0;

/// Avaliação da chamada, da melhor para a pior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rating {
    Excellent,
    Good,
    Fair,
    Poor,
}

impl Rating {
    pub fn from_mos(mos: f64) -> Rating {
        if mos >= 4.0 {
            Rating::Excellent
        } else if mos >= 3.6 {
            Rating::Good
        } else if mos >= 3.1 {
            Rating::Fair
        } else {
            Rating::Poor
        }
    }

    /// Texto para o usuário (pt-BR).
    pub fn label(self) -> &'static str {
        match self {
            Rating::Excellent => "Excelente",
            Rating::Good => "Boa",
            Rating::Fair => "Regular",
            Rating::Poor => "Ruim",
        }
    }
}

/// Principal motivo de a nota não ser máxima.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    Loss,
    Delay,
    Jitter,
}

impl Cause {
    pub fn label(self) -> &'static str {
        match self {
            Cause::Loss => "perda de pacotes",
            Cause::Delay => "latência alta",
            Cause::Jitter => "oscilação (jitter) alta",
        }
    }
}

/// Uma leitura: o que aconteceu desde a anterior.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    /// Tempo de ida e volta, em ms (`None` enquanto não há relatório RTCP).
    pub rtt_ms: Option<f64>,
    /// Maior jitter entre os dois sentidos, em ms.
    pub jitter_ms: f64,
    /// Perda de pacotes no intervalo, em %, nos dois sentidos somados.
    pub loss_pct: f64,
}

/// Fator R (0..100) do modelo E, com atraso `delay_ms` (um sentido) e perda `loss_pct`.
fn r_factor(delay_ms: f64, loss_pct: f64) -> f64 {
    // Atraso: penalidade pequena até ~177 ms, cresce depressa depois disso.
    let id = 0.024 * delay_ms + 0.11 * (delay_ms - 177.3).max(0.0);
    // Perda: G.711 com ocultação de perda (Ie = 0, Bpl = 25,1), perda aleatória.
    let ie_eff = 95.0 * loss_pct / (loss_pct + 25.1);
    (93.2 - id - ie_eff).clamp(0.0, 100.0)
}

/// Nota MOS (1,0 a 4,5) para o atraso de um sentido e a perda dados.
pub fn mos(delay_ms: f64, loss_pct: f64) -> f64 {
    let r = r_factor(delay_ms, loss_pct);
    if r <= 0.0 {
        1.0
    } else {
        (1.0 + 0.035 * r + 7.0e-6 * r * (r - 60.0) * (100.0 - r)).clamp(1.0, 4.5)
    }
}

impl Point {
    /// Atraso estimado de um sentido: metade do RTT, o jitter absorvido pelo buffer
    /// (aproximado por 2× o jitter) e o atraso fixo do áudio.
    pub fn delay_ms(&self) -> f64 {
        self.rtt_ms.unwrap_or(0.0) / 2.0 + 2.0 * self.jitter_ms + FIXED_DELAY_MS
    }

    pub fn mos(&self) -> f64 {
        mos(self.delay_ms(), self.loss_pct)
    }
}

/// Resumo da chamada inteira.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Summary {
    pub rtt_avg_ms: Option<f64>,
    pub rtt_min_ms: Option<f64>,
    pub rtt_max_ms: Option<f64>,
    pub jitter_avg_ms: f64,
    pub jitter_max_ms: f64,
    pub loss_pct: f64,
    pub mos_avg: f64,
    pub worst: Rating,
    pub samples: usize,
}

/// Histórico de qualidade de uma chamada.
#[derive(Debug, Clone, Default)]
pub struct QualityMonitor {
    points: VecDeque<Point>,
    /// Contadores acumulados da leitura anterior (para achar o que mudou no intervalo).
    last: Option<Counters>,
    // Totais da chamada, para o resumo (o gráfico guarda só os últimos 5 minutos).
    n: usize,
    rtt_n: usize,
    rtt_sum: f64,
    rtt_min: Option<f64>,
    rtt_max: Option<f64>,
    jitter_sum: f64,
    jitter_max: f64,
    mos_sum: f64,
    worst_mos: Option<f64>,
    received: u64,
    lost: u64,
    codec: Option<String>,
    srtp: Option<String>,
}

#[derive(Debug, Clone, Copy)]
struct Counters {
    rx_packets: u32,
    tx_packets: u32,
    rx_lost: i32,
    tx_lost: i32,
}

impl QualityMonitor {
    pub fn new() -> Self {
        Self::default()
    }

    /// Registra a leitura mais recente das estatísticas da chamada.
    pub fn record(&mut self, s: &CallStats) {
        let now = Counters {
            rx_packets: s.rx_packets,
            tx_packets: s.tx_packets,
            rx_lost: s.rx_lost,
            tx_lost: s.tx_lost,
        };
        // Perda no intervalo = perdidos novos / (recebidos + perdidos novos). Os contadores
        // do RTCP só crescem; se algum recuar (reinício da mídia, ex.: após hold), não conta.
        let prev = self.last.replace(now).unwrap_or(Counters {
            rx_packets: 0,
            tx_packets: 0,
            rx_lost: 0,
            tx_lost: 0,
        });
        let rx_new = s.rx_packets.saturating_sub(prev.rx_packets) as u64;
        let tx_new = s.tx_packets.saturating_sub(prev.tx_packets) as u64;
        let rx_lost_new = (s.rx_lost - prev.rx_lost).max(0) as u64;
        let tx_lost_new = (s.tx_lost - prev.tx_lost).max(0) as u64;
        let total = rx_new + rx_lost_new + tx_new + tx_lost_new;
        let lost_new = rx_lost_new + tx_lost_new;
        let loss_pct = if total == 0 {
            0.0
        } else {
            lost_new as f64 * 100.0 / total as f64
        };
        self.received += rx_new + tx_new;
        self.lost += lost_new;

        let point = Point {
            rtt_ms: s.rtt_ms,
            jitter_ms: s.rx_jitter_ms.max(s.tx_jitter_ms),
            loss_pct,
        };
        if self.points.len() == MAX_POINTS {
            self.points.pop_front();
        }
        self.points.push_back(point);

        self.n += 1;
        self.jitter_sum += point.jitter_ms;
        self.jitter_max = self.jitter_max.max(point.jitter_ms);
        if let Some(rtt) = point.rtt_ms {
            self.rtt_n += 1;
            self.rtt_sum += rtt;
            self.rtt_min = Some(self.rtt_min.map_or(rtt, |m| m.min(rtt)));
            self.rtt_max = Some(self.rtt_max.map_or(rtt, |m| m.max(rtt)));
        }
        let m = point.mos();
        self.mos_sum += m;
        self.worst_mos = Some(self.worst_mos.map_or(m, |w| w.min(m)));
        if s.codec.is_some() {
            self.codec = s.codec.clone();
        }
        self.srtp = s.srtp.clone();
    }

    /// Pontos do gráfico, do mais antigo ao mais novo.
    pub fn points(&self) -> impl ExactSizeIterator<Item = &Point> {
        self.points.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    pub fn last(&self) -> Option<&Point> {
        self.points.back()
    }

    pub fn codec(&self) -> Option<&str> {
        self.codec.as_deref()
    }

    pub fn srtp(&self) -> Option<&str> {
        self.srtp.as_deref()
    }

    fn recent(&self) -> impl Iterator<Item = &Point> {
        self.points.iter().rev().take(RECENT_POINTS)
    }

    /// Situação nos últimos 30 s: a nota vem da **média** de perda, RTT e jitter da janela
    /// (um pico isolado não derruba a nota; uma piora que se mantém, sim).
    pub fn rating(&self) -> Option<Rating> {
        self.window().map(|(point, _)| Rating::from_mos(point.mos()))
    }

    /// Principal causa de a situação atual não ser "Excelente" (`None` se está tudo bem).
    pub fn cause(&self) -> Option<Cause> {
        let (p, _) = self.window()?;
        if Rating::from_mos(p.mos()) == Rating::Excellent {
            return None;
        }
        // Quanto cada fator tira da nota, isoladamente: o maior é o culpado.
        let base = mos(FIXED_DELAY_MS, 0.0);
        let by_loss = base - mos(FIXED_DELAY_MS, p.loss_pct);
        let by_delay = base - mos(p.rtt_ms.unwrap_or(0.0) / 2.0 + FIXED_DELAY_MS, 0.0);
        let by_jitter = base - mos(2.0 * p.jitter_ms + FIXED_DELAY_MS, 0.0);
        let worst = by_loss.max(by_delay).max(by_jitter);
        if worst <= 0.0 {
            None
        } else if worst == by_loss {
            Some(Cause::Loss)
        } else if worst == by_delay {
            Some(Cause::Delay)
        } else {
            Some(Cause::Jitter)
        }
    }

    /// Média dos pontos recentes, e quantos eram.
    fn window(&self) -> Option<(Point, usize)> {
        let pts: Vec<&Point> = self.recent().collect();
        if pts.is_empty() {
            return None;
        }
        let n = pts.len() as f64;
        let rtts: Vec<f64> = pts.iter().filter_map(|p| p.rtt_ms).collect();
        Some((
            Point {
                rtt_ms: (!rtts.is_empty()).then(|| rtts.iter().sum::<f64>() / rtts.len() as f64),
                jitter_ms: pts.iter().map(|p| p.jitter_ms).sum::<f64>() / n,
                loss_pct: pts.iter().map(|p| p.loss_pct).sum::<f64>() / n,
            },
            pts.len(),
        ))
    }

    /// Resumo da chamada inteira (`None` se nada foi medido).
    pub fn summary(&self) -> Option<Summary> {
        if self.n == 0 {
            return None;
        }
        let total = self.received + self.lost;
        Some(Summary {
            rtt_avg_ms: (self.rtt_n > 0).then(|| self.rtt_sum / self.rtt_n as f64),
            rtt_min_ms: self.rtt_min,
            rtt_max_ms: self.rtt_max,
            jitter_avg_ms: self.jitter_sum / self.n as f64,
            jitter_max_ms: self.jitter_max,
            loss_pct: if total == 0 {
                0.0
            } else {
                self.lost as f64 * 100.0 / total as f64
            },
            mos_avg: self.mos_sum / self.n as f64,
            worst: Rating::from_mos(self.worst_mos.unwrap_or(4.4)),
            samples: self.n,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Estatísticas acumuladas após `secs` segundos de uma chamada de 50 pacotes/s por sentido.
    fn stats(secs: u32, lost: i32, rtt: Option<f64>, jitter: f64) -> CallStats {
        CallStats {
            rx_packets: 50 * secs,
            tx_packets: 50 * secs,
            rx_lost: lost,
            tx_lost: 0,
            rtt_ms: rtt,
            rx_jitter_ms: jitter,
            tx_jitter_ms: 0.0,
            codec: Some("PCMU/8000".into()),
            srtp: None,
        }
    }

    #[test]
    fn mos_scale_is_sane() {
        // Rede boa: perto do máximo do G.711 (≈ 4,4).
        assert!(mos(40.0, 0.0) > 4.3);
        // Perda e atraso pioram a nota, monotonicamente.
        assert!(mos(40.0, 2.0) < mos(40.0, 0.0));
        assert!(mos(40.0, 10.0) < mos(40.0, 2.0));
        assert!(mos(400.0, 0.0) < mos(150.0, 0.0));
        // Piso.
        assert_eq!(mos(2000.0, 80.0), 1.0);
        // Valores de referência do modelo E: 5 % de perda ≈ 3,5 a 3,7; 20 % é ruim.
        let five = mos(40.0, 5.0);
        assert!((3.3..3.9).contains(&five), "{five}");
        assert!(mos(40.0, 20.0) < 2.5);
    }

    #[test]
    fn rating_thresholds() {
        assert_eq!(Rating::from_mos(4.3), Rating::Excellent);
        assert_eq!(Rating::from_mos(3.8), Rating::Good);
        assert_eq!(Rating::from_mos(3.3), Rating::Fair);
        assert_eq!(Rating::from_mos(2.0), Rating::Poor);
        assert!(Rating::Excellent < Rating::Poor);
    }

    #[test]
    fn empty_monitor_has_nothing() {
        let m = QualityMonitor::new();
        assert!(m.is_empty());
        assert!(m.rating().is_none());
        assert!(m.cause().is_none());
        assert!(m.summary().is_none());
    }

    #[test]
    fn clean_call_is_excellent() {
        let mut m = QualityMonitor::new();
        for i in 1..=5 {
            m.record(&stats(i * 2, 0, Some(20.0), 2.0));
        }
        assert_eq!(m.rating(), Some(Rating::Excellent));
        assert_eq!(m.cause(), None);
        let s = m.summary().unwrap();
        assert_eq!(s.loss_pct, 0.0);
        assert_eq!(s.rtt_avg_ms, Some(20.0));
        assert_eq!(s.samples, 5);
        assert_eq!(m.codec(), Some("PCMU/8000"));
    }

    #[test]
    fn loss_is_measured_per_interval_not_cumulative() {
        let mut m = QualityMonitor::new();
        // 100 pacotes por sentido por leitura; 10 perdidos só na segunda.
        m.record(&stats(2, 0, None, 1.0));
        m.record(&stats(4, 10, None, 1.0));
        m.record(&stats(6, 10, None, 1.0));
        let pts: Vec<_> = m.points().collect();
        assert_eq!(pts[0].loss_pct, 0.0);
        // 10 perdidos em (100 rx + 10 perdidos + 100 tx) ≈ 4,8 %
        assert!((pts[1].loss_pct - 4.76).abs() < 0.1, "{}", pts[1].loss_pct);
        assert_eq!(pts[2].loss_pct, 0.0, "a perda antiga não pode repetir");
    }

    #[test]
    fn counters_going_backwards_do_not_panic_or_count() {
        let mut m = QualityMonitor::new();
        m.record(&stats(10, 5, None, 1.0));
        // a mídia reiniciou (ex.: retomada de um hold): contadores voltam a zero
        m.record(&stats(1, 0, None, 1.0));
        assert_eq!(m.last().unwrap().loss_pct, 0.0);
    }

    #[test]
    fn sustained_loss_degrades_rating_and_names_the_cause() {
        let mut m = QualityMonitor::new();
        let mut lost = 0;
        for i in 1..=10 {
            lost += 10; // ~5 % por leitura, sustentado
            m.record(&stats(i * 2, lost, Some(30.0), 3.0));
        }
        assert!(m.rating().unwrap() >= Rating::Fair);
        assert_eq!(m.cause(), Some(Cause::Loss));
    }

    #[test]
    fn high_latency_is_named() {
        let mut m = QualityMonitor::new();
        for i in 1..=5 {
            m.record(&stats(i * 2, 0, Some(700.0), 3.0));
        }
        assert!(m.rating().unwrap() > Rating::Excellent);
        assert_eq!(m.cause(), Some(Cause::Delay));
    }

    #[test]
    fn high_jitter_is_named() {
        let mut m = QualityMonitor::new();
        for i in 1..=5 {
            m.record(&stats(i * 2, 0, Some(30.0), 200.0));
        }
        assert!(m.rating().unwrap() > Rating::Excellent);
        assert_eq!(m.cause(), Some(Cause::Jitter));
    }

    #[test]
    fn a_single_spike_does_not_sink_the_rating() {
        let mut m = QualityMonitor::new();
        let mut lost = 0;
        for i in 1..=15 {
            if i == 8 {
                lost += 20;
            }
            m.record(&stats(i * 2, lost, Some(20.0), 2.0));
        }
        // 1 leitura ruim em 15: a média da janela continua boa
        assert!(m.rating().unwrap() <= Rating::Good);
        // mas o resumo da chamada lembra da perda
        assert!(m.summary().unwrap().loss_pct > 0.0);
    }

    #[test]
    fn history_is_capped_but_summary_keeps_everything() {
        let mut m = QualityMonitor::new();
        for i in 1..=(MAX_POINTS as u32 + 50) {
            m.record(&stats(i * 2, 0, Some(10.0), 1.0));
        }
        assert_eq!(m.points().len(), MAX_POINTS);
        assert_eq!(m.summary().unwrap().samples, MAX_POINTS + 50);
    }

    #[test]
    fn rtt_is_optional_until_rtcp_arrives() {
        let mut m = QualityMonitor::new();
        m.record(&stats(2, 0, None, 1.0));
        assert!(m.summary().unwrap().rtt_avg_ms.is_none());
        m.record(&stats(4, 0, Some(40.0), 1.0));
        assert_eq!(m.summary().unwrap().rtt_avg_ms, Some(40.0));
        assert_eq!(m.summary().unwrap().rtt_max_ms, Some(40.0));
    }
}
