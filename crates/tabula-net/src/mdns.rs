//! mDNS: 노트북 IP가 바뀌어도 태블릿이 지문으로 다시 찾게 함.
//! 학교·회사 와이파이는 mDNS를 막는 경우가 많아서, 못 찾으면 QR에 있던 주소로 fallback.

use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use anyhow::Result;
use mdns_sd::{IfKind, ServiceDaemon, ServiceEvent, ServiceInfo};
use tabula_proto::{MDNS_SERVICE, PROTOCOL_VERSION};

use crate::identity::Fingerprint;

/// 루프백을 끈 mDNS 데몬. mdns-sd는 기본으로 127.0.0.1도 광고하는데, 그러면 태블릿이
/// 자기 자신한테 먼저 붙으려다 연결 타임아웃(3초)을 기다리고 그 주소를 저장까지 해버림.
fn daemon() -> Result<ServiceDaemon> {
    let d = ServiceDaemon::new()?;
    d.disable_interface(vec![IfKind::LoopbackV4, IfKind::LoopbackV6])?;
    Ok(d)
}

/// 다른 기기에서 붙을 수 있는 주소인지. 예전 버전 노트북이 광고한 루프백 같은 걸 거름.
fn reachable(ip: &Ipv4Addr) -> bool {
    !(ip.is_loopback() || ip.is_link_local() || ip.is_unspecified())
}

pub struct Advertiser {
    daemon: ServiceDaemon,
}

impl Advertiser {
    pub fn start(host_name: &str, port: u16, fp: &Fingerprint) -> Result<Self> {
        let daemon = daemon()?;
        let instance = format!("tabula-{}", fp.short());
        let host: String = host_name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '-'
                }
            })
            .collect();
        let host = format!(
            "{}.local.",
            if host.is_empty() {
                "tabula-host"
            } else {
                &host
            }
        );
        let props = [
            ("fp", fp.to_string()),
            ("v", PROTOCOL_VERSION.to_string()),
            ("n", host_name.to_string()),
        ];
        let info = ServiceInfo::new(MDNS_SERVICE, &instance, &host, "", port, &props[..])?
            .enable_addr_auto();
        daemon.register(info)?;
        Ok(Advertiser { daemon })
    }
}

impl Drop for Advertiser {
    fn drop(&mut self) {
        let _ = self.daemon.shutdown();
    }
}

/// 지문이 `fp`인 노트북을 찾아 주소 목록을 돌려줌 (블로킹, 최대 `timeout`).
pub fn find_host(fp: &Fingerprint, timeout: Duration) -> Result<Vec<SocketAddr>> {
    let daemon = daemon()?;
    let rx = daemon.browse(MDNS_SERVICE)?;
    let want = fp.to_string();
    let deadline = Instant::now() + timeout;
    let mut found = Vec::new();
    while let Some(left) = deadline.checked_duration_since(Instant::now()) {
        match rx.recv_timeout(left) {
            Ok(ServiceEvent::ServiceResolved(svc))
                if svc.get_property_val_str("fp") == Some(want.as_str()) =>
            {
                found = svc
                    .get_addresses_v4()
                    .into_iter()
                    .filter(reachable)
                    .map(|ip| SocketAddr::new(ip.into(), svc.port))
                    .collect();
                if !found.is_empty() {
                    break;
                }
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    let _ = daemon.shutdown();
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_unreachable_addrs() {
        assert!(!reachable(&Ipv4Addr::LOCALHOST));
        assert!(!reachable(&Ipv4Addr::new(127, 0, 1, 1)));
        assert!(!reachable(&Ipv4Addr::new(169, 254, 3, 4)));
        assert!(!reachable(&Ipv4Addr::UNSPECIFIED));
        assert!(reachable(&Ipv4Addr::new(172, 30, 1, 90)));
        assert!(reachable(&Ipv4Addr::new(100, 101, 4, 1)));
    }
}
