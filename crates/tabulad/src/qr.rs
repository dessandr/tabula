//! 터미널에 페어링 QR 출력.

use qrcode::render::unicode::Dense1x2;
use qrcode::QrCode;
use tabula_net::PairingOffer;

pub fn print_offer(offer: &PairingOffer) {
    let uri = offer.to_uri();
    match QrCode::new(uri.as_bytes()) {
        Ok(code) => {
            // 어두운 터미널 배경에서 잘 읽히게 색을 뒤집음
            let art = code
                .render::<Dense1x2>()
                .dark_color(Dense1x2::Light)
                .light_color(Dense1x2::Dark)
                .quiet_zone(true)
                .build();
            println!("\n{art}");
        }
        Err(e) => eprintln!("QR 생성 실패: {e}"),
    }
    let hosts: Vec<String> = offer.hosts.iter().map(|h| h.to_string()).collect();
    println!("태블릿 앱으로 스캔 (5분간 유효, 한 번만 씀)");
    println!(
        "주소: {} / 포트 {}  지문 {}",
        hosts.join(", "),
        offer.port,
        offer.fingerprint.short()
    );
    println!("URI: {uri}\n");
    if offer.hosts.is_empty() {
        println!("주의: LAN 주소를 못 찾았음. 와이파이 연결을 확인해줘.");
    }
}
