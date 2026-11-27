//! tabula 연결 계층.
//!
//! - [`identity`]: 기기별 자체서명 인증서. 신뢰는 CA가 아니라 SHA-256 지문으로 함.
//! - [`pairing`]: QR에 담는 페어링 제안(URI)과 페어링된 기기 목록.
//! - [`tls`]: 지문 핀닝 검증기와 quinn 설정.
//! - [`server`]: 노트북 데몬 쪽 QUIC 서버.
//! - [`client`]: 태블릿(또는 테스트용 가짜 태블릿) 쪽 클라이언트.
//! - [`mdns`]: 같은 와이파이에서 노트북 찾기.
//!
//! 보안 모델: 첫 연결은 QR로 받은 (노트북 지문, 일회용 토큰)으로 상호 확인하고,
//! 노트북은 태블릿 인증서 지문을 저장해서 이후엔 지문만으로 받아줌.

pub mod client;
pub mod framing;
pub mod identity;
pub mod mdns;
pub mod pairing;
pub mod server;
pub mod tls;

pub use identity::{Fingerprint, Identity};
pub use pairing::{PairedDevice, PairedStore, PairingOffer};

/// 현재 시각 (마이크로초). Ping/Pong 왕복 시간 측정용.
pub fn now_us() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as u64)
        .unwrap_or(0)
}

/// 노트북의 LAN IPv4 주소들. 루프백과 흔한 가상 브리지는 뺌.
pub fn lan_ipv4_addrs() -> Vec<std::net::IpAddr> {
    let skip = ["docker", "br-", "virbr", "veth", "lxc", "vmnet", "vboxnet"];
    let mut out = Vec::new();
    if let Ok(ifs) = if_addrs::get_if_addrs() {
        for i in ifs {
            if i.is_loopback() || skip.iter().any(|p| i.name.starts_with(p)) {
                continue;
            }
            if let std::net::IpAddr::V4(v4) = i.ip() {
                if !v4.is_link_local() {
                    out.push(std::net::IpAddr::V4(v4));
                }
            }
        }
    }
    out
}
