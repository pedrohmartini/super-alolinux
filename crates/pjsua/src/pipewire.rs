//! Aparelhos de som do PipeWire (alto-falante interno, fone USB...) como dispositivos ALSA.
//!
//! O pjproject só tem backend ALSA, e pelo ALSA os nomes `pipewire`/`default` sempre vão para
//! o aparelho padrão do sistema. O plugin ALSA do PipeWire aceita escolher o aparelho:
//! `pipewire:NODE=<node.name>`. Aqui pedimos a lista ao `pw-dump` (com limite de tempo) e a
//! entregamos ao PJSIP junto com os dispositivos ALSA de sempre.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Prefixo do nome ALSA de um aparelho do PipeWire.
pub const NODE_PREFIX: &str = "pipewire:NODE=";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// `node.name` do PipeWire (estável entre reinícios para o mesmo aparelho).
    pub name: String,
    /// Nome amigável, o mesmo das Configurações do GNOME.
    pub description: String,
    /// Saída (`Audio/Sink`) ou entrada (`Audio/Source`).
    pub output: bool,
}

impl Node {
    pub fn alsa_name(&self) -> String {
        format!("{NODE_PREFIX}{}", self.name)
    }
}

/// Aparelhos do PipeWire em execução; vazio se não houver PipeWire, `pw-dump` ou resposta
/// em até 2 s.
pub fn nodes() -> Vec<Node> {
    run_pw_dump(Duration::from_secs(2))
        .map(|json| parse(&json))
        .unwrap_or_default()
}

fn run_pw_dump(limit: Duration) -> Option<String> {
    let mut child = Command::new("pw-dump")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // Lê em outra thread: a saída pode passar do buffer do pipe antes de o processo terminar.
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        out.read_to_string(&mut s).ok().map(|_| s)
    });
    let deadline = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) | Err(_) => return None,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    reader.join().ok().flatten()
}

/// Volume de uma saída de som no sistema, como nas Configurações do GNOME.
#[derive(Debug, Clone, PartialEq)]
pub struct OutputVolume {
    /// Nome amigável do aparelho.
    pub description: String,
    /// 0 a 100 (pode passar de 100 com amplificação); o maior entre os canais.
    pub percent: u32,
    pub muted: bool,
}

/// Volume da saída `node` (`node.name`), ou da saída padrão do sistema se `None`. `None` sem
/// PipeWire, sem `pw-dump` em até 2 s ou se o aparelho não existir.
pub fn output_volume(node: Option<&str>) -> Option<OutputVolume> {
    parse_output_volume(&run_pw_dump(Duration::from_secs(2))?, node)
}

fn parse_output_volume(json: &str, node: Option<&str>) -> Option<OutputVolume> {
    let serde_json::Value::Array(objects) = serde_json::from_str(json).ok()? else {
        return None;
    };
    let default_sink = || {
        objects.iter().find_map(|o| {
            if o.get("props")?.get("metadata.name")?.as_str()? != "default" {
                return None;
            }
            o.get("metadata")?.as_array()?.iter().find_map(|m| {
                (m.get("key")?.as_str()? == "default.audio.sink")
                    .then(|| m.get("value")?.get("name")?.as_str())
                    .flatten()
            })
        })
    };
    let target = match node {
        Some(n) => n,
        None => default_sink()?,
    };
    objects.iter().find_map(|o| {
        let info = o.get("info")?;
        let props = info.get("props")?;
        if props.get("media.class")?.as_str()? != "Audio/Sink"
            || props.get("node.name")?.as_str()? != target
        {
            return None;
        }
        let p = info
            .get("params")?
            .get("Props")?
            .as_array()?
            .iter()
            .find(|p| p.get("channelVolumes").is_some())?;
        // O PipeWire guarda o volume em escala cúbica; o GNOME e o `wpctl` mostram a raiz.
        let linear = p
            .get("channelVolumes")?
            .as_array()?
            .iter()
            .filter_map(|v| v.as_f64())
            .fold(0.0f64, f64::max);
        Some(OutputVolume {
            description: props
                .get("node.description")
                .and_then(|d| d.as_str())
                .unwrap_or(target)
                .to_string(),
            percent: (linear.cbrt() * 100.0).round() as u32,
            muted: p.get("mute").and_then(|m| m.as_bool()).unwrap_or(false),
        })
    })
}

/// Extrai as saídas e entradas de áudio da resposta do `pw-dump`.
pub fn parse(json: &str) -> Vec<Node> {
    let Ok(serde_json::Value::Array(objects)) = serde_json::from_str(json) else {
        return Vec::new();
    };
    let mut nodes: Vec<Node> = objects
        .iter()
        .filter_map(|o| {
            let props = o.get("info")?.get("props")?;
            let output = match props.get("media.class")?.as_str()? {
                "Audio/Sink" => true,
                "Audio/Source" => false,
                _ => return None,
            };
            let name = props.get("node.name")?.as_str()?.to_string();
            let description = props
                .get("node.description")
                .and_then(|d| d.as_str())
                .filter(|d| !d.trim().is_empty())
                .unwrap_or(&name)
                .to_string();
            Some(Node {
                name,
                description,
                output,
            })
        })
        .collect();
    nodes.sort_by(|a, b| a.description.cmp(&b.description));
    nodes.dedup_by(|a, b| a.name == b.name);
    nodes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sinks_and_sources_only() {
        let json = r#"[
          {"type":"PipeWire:Interface:Node","info":{"props":{
            "media.class":"Audio/Sink",
            "node.name":"alsa_output.pci-0000_00_1f.3.analog-stereo",
            "node.description":"Áudio interno Estéreo analógico"}}},
          {"type":"PipeWire:Interface:Node","info":{"props":{
            "media.class":"Audio/Source",
            "node.name":"alsa_input.usb-Plantronics-00.analog-stereo",
            "node.description":"Plantronics Blackwire 3210 Series Estéreo analógico"}}},
          {"type":"PipeWire:Interface:Node","info":{"props":{
            "media.class":"Stream/Output/Audio","node.name":"speech-dispatcher-dummy"}}},
          {"type":"PipeWire:Interface:Node","info":{"props":{
            "media.class":"Audio/Sink","node.name":"sem_descricao"}}},
          {"type":"PipeWire:Interface:Client","info":{"props":{}}},
          {"type":"PipeWire:Interface:Core"}
        ]"#;
        let n = parse(json);
        assert_eq!(n.len(), 3);
        assert_eq!(
            n[0].description,
            "Plantronics Blackwire 3210 Series Estéreo analógico"
        );
        assert!(!n[0].output);
        assert_eq!(n[1].description, "sem_descricao"); // sem descrição: usa o nome
        assert_eq!(
            n[2].alsa_name(),
            "pipewire:NODE=alsa_output.pci-0000_00_1f.3.analog-stereo"
        );
        assert!(n[2].output);
    }

    #[test]
    fn output_volume_of_a_node_and_of_the_default() {
        let json = r#"[
          {"type":"PipeWire:Interface:Metadata","props":{"metadata.name":"default"},
           "metadata":[{"subject":0,"key":"default.audio.sink","value":{"name":"fone"}}]},
          {"type":"PipeWire:Interface:Node","info":{
            "props":{"media.class":"Audio/Sink","node.name":"interno",
                     "node.description":"Áudio interno"},
            "params":{"Props":[{"mute":false,"channelVolumes":[0.000027,0.000027]},{}]}}},
          {"type":"PipeWire:Interface:Node","info":{
            "props":{"media.class":"Audio/Sink","node.name":"fone"},
            "params":{"Props":[{"mute":true,"channelVolumes":[1.0]}]}}}
        ]"#;
        let v = parse_output_volume(json, Some("interno")).unwrap();
        assert_eq!(
            (v.description.as_str(), v.percent, v.muted),
            ("Áudio interno", 3, false)
        );
        let d = parse_output_volume(json, None).unwrap();
        assert_eq!(
            (d.description.as_str(), d.percent, d.muted),
            ("fone", 100, true)
        );
        assert_eq!(parse_output_volume(json, Some("sumiu")), None);
        assert_eq!(parse_output_volume("[]", None), None);
    }

    #[test]
    fn invalid_output_gives_empty_list() {
        assert!(parse("").is_empty());
        assert!(parse("{}").is_empty());
        assert!(parse("[1, 2]").is_empty());
    }
}
