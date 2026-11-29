//! Detecta se a economia de energia do Wi-Fi está ligada: o rádio "cochila" quando há pouco
//! tráfego e a voz chega com atraso e oscilação. É uma causa comum de áudio picotado em
//! notebook. O programa só avisa; nunca altera a rede.
//!
//! As funções que consultam o sistema (`check`) rodam programas externos (`ip`, `iw`,
//! `nmcli`) e podem demorar: a interface deve chamá-las fora da thread principal.

use std::fs;
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Tempo máximo para cada programa consultado.
const TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PowerSave {
    pub interface: String,
    /// Nome da conexão no NetworkManager, quando ele a administra.
    pub connection: Option<String>,
}

impl PowerSave {
    /// Comando que desliga a economia até a próxima conexão ao Wi-Fi.
    pub fn temporary_command(&self) -> String {
        format!("sudo iw dev {} set power_save off", quote(&self.interface))
    }

    /// Comando que desliga a economia de vez nesta rede.
    pub fn permanent_command(&self) -> Option<String> {
        self.connection.as_ref().map(|c| {
            format!(
                "sudo nmcli connection modify {} 802-11-wireless.powersave 2",
                quote(c)
            )
        })
    }
}

/// Protege um nome para ser colado no terminal (aspas simples, como o `sh` espera).
fn quote(text: &str) -> String {
    let simple = !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c));
    if simple {
        text.to_string()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

/// Interface sem fio em uso com a economia ligada. `None` também se não der para saber
/// (programa ausente, tempo esgotado, rede por cabo).
pub fn check() -> Option<PowerSave> {
    let route = run(&["ip", "-o", "route", "show", "default"])?;
    for interface in candidates(interface_of_route(&route), Path::new("/sys/class/net")) {
        let reply = run(&["iw", "dev", &interface, "get", "power_save"]);
        if reply.is_some_and(|t| t.contains("Power save: on")) {
            let connection = run(&[
                "nmcli",
                "-e",
                "no",
                "-g",
                "GENERAL.CONNECTION",
                "device",
                "show",
                &interface,
            ])
            .map(|n| n.trim_end_matches('\n').to_string())
            .filter(|n| !n.is_empty());
            return Some(PowerSave {
                interface,
                connection,
            });
        }
    }
    None
}

/// Roda um programa e devolve o que ele escreveu, ou `None` se falhar ou passar do tempo.
fn run(args: &[&str]) -> Option<String> {
    let mut child = Command::new(args[0])
        .args(&args[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let start = Instant::now();
    loop {
        match child.try_wait().ok()? {
            Some(status) if status.success() => break,
            Some(_) => return None,
            None if start.elapsed() > TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    let mut out = String::new();
    child.stdout.take()?.read_to_string(&mut out).ok()?;
    Some(out)
}

/// Interface da rota padrão preferida, que é a primeira listada.
fn interface_of_route(route: &str) -> Option<&str> {
    let mut parts = route.lines().next()?.split_whitespace();
    parts.find(|p| *p == "dev")?;
    parts.next()
}

/// Interfaces sem fio por onde o tráfego pode estar passando.
fn candidates(route: Option<&str>, root: &Path) -> Vec<String> {
    let wireless = |name: &str| root.join(name).join("wireless").exists();
    if let Some(name) = route {
        if wireless(name) {
            return vec![name.into()];
        }
        // Por cabo, a economia do Wi-Fi não interfere. Já uma VPN (sem dispositivo
        // físico) pode estar passando por ele.
        if root.join(name).join("device").exists() {
            return Vec::new();
        }
    }
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| {
            wireless(n)
                && fs::read_to_string(root.join(n).join("operstate"))
                    .is_ok_and(|s| s.trim() == "up")
        })
        .collect();
    names.sort();
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_preferred_route_interface() {
        let route = "default via 10.0.0.1 dev wlp1s0 proto dhcp metric 600 \n\
                     default via 10.0.1.1 dev enp2s0 metric 700\n";
        assert_eq!(interface_of_route(route), Some("wlp1s0"));
        assert_eq!(interface_of_route(""), None);
    }

    #[test]
    fn picks_interfaces_by_route() {
        let root = std::env::temp_dir().join(format!("alolinux-wifi-{}", std::process::id()));
        for dir in ["wlan0/wireless", "wlan0/device", "eth0/device", "tun0"] {
            fs::create_dir_all(root.join(dir)).unwrap();
        }
        fs::write(root.join("wlan0/operstate"), "up\n").unwrap();

        assert_eq!(candidates(Some("wlan0"), &root), ["wlan0"]);
        assert!(
            candidates(Some("eth0"), &root).is_empty(),
            "cabo: não interfere"
        );
        assert_eq!(
            candidates(Some("tun0"), &root),
            ["wlan0"],
            "VPN passa pelo Wi-Fi"
        );
        fs::write(root.join("wlan0/operstate"), "down\n").unwrap();
        assert!(candidates(None, &root).is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn commands_are_safe_to_paste() {
        let ps = PowerSave {
            interface: "wlp1s0".into(),
            connection: Some("Casa d'Ana; ls".into()),
        };
        assert_eq!(
            ps.temporary_command(),
            "sudo iw dev wlp1s0 set power_save off"
        );
        // o nome com aspas e `;` vira UM argumento só
        assert_eq!(
            ps.permanent_command().unwrap(),
            r"sudo nmcli connection modify 'Casa d'\''Ana; ls' 802-11-wireless.powersave 2"
        );
        assert!(PowerSave {
            interface: "wlan0".into(),
            connection: None
        }
        .permanent_command()
        .is_none());
    }

    #[test]
    fn missing_program_is_none_not_a_panic() {
        assert!(run(&["alolinux-programa-que-nao-existe"]).is_none());
        assert!(run(&["false"]).is_none());
        assert_eq!(run(&["echo", "oi"]).as_deref(), Some("oi\n"));
    }
}
