//! Descoberta de dispositivos Google Cast na rede local via mDNS (`_googlecast._tcp.local.`).

use std::net::{IpAddr, SocketAddr, UdpSocket};

use mdns_sd::{ServiceDaemon, ServiceEvent};

pub const SERVICE_TYPE: &str = "_googlecast._tcp.local.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// Nome completo do serviço mDNS (estável enquanto o aparelho existir).
    pub id: String,
    /// Nome amigável (TXT `fn`), ex.: "TV da Sala".
    pub name: String,
    /// Modelo (TXT `md`), ex.: "Chromecast", "Google Home Mini".
    pub model: String,
    pub addr: SocketAddr,
}

pub enum DiscoveryEvent {
    Found(Device),
    Removed(String),
}

/// Navegação mDNS em segundo plano (o daemon do `mdns-sd` tem sua própria thread).
pub struct Discovery {
    daemon: ServiceDaemon,
    events: mdns_sd::Receiver<ServiceEvent>,
}

impl Discovery {
    pub fn start() -> anyhow::Result<Self> {
        let daemon = ServiceDaemon::new()?;
        let events = daemon.browse(SERVICE_TYPE)?;
        Ok(Self { daemon, events })
    }

    /// Eventos acumulados desde a última chamada (não bloqueia).
    pub fn poll(&self) -> Vec<DiscoveryEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.events.try_recv() {
            match ev {
                ServiceEvent::ServiceResolved(info) => {
                    let ips: Vec<IpAddr> = info.addresses.iter().map(|a| a.to_ip_addr()).collect();
                    // IPv4 primeiro: é o que o receptor usa para baixar a mídia na maioria das redes.
                    let Some(ip) = ips.iter().find(|ip| ip.is_ipv4()).or_else(|| ips.first()).copied() else {
                        continue;
                    };
                    let txt = |k: &str| info.txt_properties.get_property_val_str(k).unwrap_or("").trim().to_string();
                    let mut name = txt("fn");
                    if name.is_empty() {
                        name = mdns_sd::instance_name_unescaped(&info.fullname)
                            .trim_end_matches(SERVICE_TYPE)
                            .trim_end_matches('.')
                            .to_string();
                    }
                    out.push(DiscoveryEvent::Found(Device {
                        id: info.fullname.clone(),
                        name,
                        model: txt("md"),
                        addr: SocketAddr::new(ip, info.port),
                    }));
                }
                ServiceEvent::ServiceRemoved(_, fullname) => out.push(DiscoveryEvent::Removed(fullname)),
                _ => {}
            }
        }
        out
    }
}

impl Drop for Discovery {
    fn drop(&mut self) {
        let _ = self.daemon.shutdown();
    }
}

/// Endereço local pelo qual `target` alcança este computador (a interface da rota até ele).
/// Não envia nenhum pacote: `connect` em UDP só escolhe a rota.
pub fn local_ip_for(target: IpAddr) -> Option<IpAddr> {
    let bind: SocketAddr = if target.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }.parse().ok()?;
    let socket = UdpSocket::bind(bind).ok()?;
    socket.connect(SocketAddr::new(target, 9)).ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_unspecified()).then_some(ip)
}

/// Monta a URL base `http://ip:porta` (com colchetes para IPv6).
pub fn http_base(ip: IpAddr, port: u16) -> String {
    match ip {
        IpAddr::V4(v4) => format!("http://{v4}:{port}"),
        IpAddr::V6(v6) => format!("http://[{v6}]:{port}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn lan_ip_selection() {
        let lo = local_ip_for("127.0.0.1".parse().unwrap());
        assert_eq!(lo, Some("127.0.0.1".parse().unwrap()));
        // Para um endereço externo (sem tráfego real), a interface escolhida nunca é loopback.
        if let Some(ip) = local_ip_for("192.0.2.1".parse().unwrap()) {
            assert!(!ip.is_loopback() && ip.is_ipv4(), "{ip}");
        }
        assert_eq!(http_base("10.0.0.2".parse().unwrap(), 80), "http://10.0.0.2:80");
        assert_eq!(http_base("fe80::1".parse().unwrap(), 8080), "http://[fe80::1]:8080");
    }

    /// Procura aparelhos reais por ~5 s: `cargo test --lib discover -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn discover_real_devices() {
        let discovery = Discovery::start().expect("mDNS indisponível");
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut found = Vec::new();
        while Instant::now() < deadline {
            for ev in discovery.poll() {
                if let DiscoveryEvent::Found(d) = ev {
                    println!("encontrado: {} ({}) em {}", d.name, d.model, d.addr);
                    found.push(d);
                }
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        println!("{} dispositivo(s) Google Cast encontrado(s)", found.len());
    }
}
