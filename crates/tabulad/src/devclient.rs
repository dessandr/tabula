//! 가짜 태블릿. 안드 앱 없이 노트북 혼자서 페어링·재연결·모드 전환을 확인할 때 씀.
//!
//! ```text
//! tabulad pair                    # 다른 터미널에서 URI 복사
//! tabulad dev-client 'tabula://pair?...'   # 첫 페어링
//! tabulad dev-client              # 이후엔 저장된 호스트로 재연결
//! ```

use std::net::SocketAddr;
use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::json;
use tabula_net::client::{connect, ClientOptions};
use tabula_net::{mdns, Fingerprint, Identity, PairingOffer};
use tabula_proto::{ClientMsg, DeviceKind, PrivilegeMethod, ScreenInfo, ServerMsg};

use crate::dirs;

pub async fn run(uri: Option<String>, name: String) -> Result<()> {
    let state = dirs()?.data.join("dev-client");
    let identity = Identity::load_or_create(&state, &name)?;
    let host_file = state.join(format!("{name}.host.json"));

    let (fp, mut addrs, token) = match uri {
        Some(u) => {
            let o = PairingOffer::from_uri(&u)?;
            (o.fingerprint, o.socket_addrs(), Some(o.token))
        }
        None => {
            let s = std::fs::read_to_string(&host_file).with_context(|| {
                format!(
                    "no saved host ({}); pass a tabula://pair URI first",
                    host_file.display()
                )
            })?;
            let v: serde_json::Value = serde_json::from_str(&s)?;
            let fp = Fingerprint::parse(v["fp"].as_str().unwrap_or_default())?;
            let addrs: Vec<SocketAddr> = v["addrs"]
                .as_array()
                .map(|a| a.iter().filter_map(|x| x.as_str()?.parse().ok()).collect())
                .unwrap_or_default();
            (fp, addrs, None)
        }
    };

    // 저장된 주소가 바뀌었을 수 있으니 mDNS로 먼저 찾아봄
    let fp2 = fp;
    if let Ok(Ok(found)) =
        tokio::task::spawn_blocking(move || mdns::find_host(&fp2, Duration::from_millis(1500)))
            .await
    {
        for a in found.into_iter().rev() {
            if !addrs.contains(&a) {
                addrs.insert(0, a);
            }
        }
    }

    let opts = ClientOptions {
        device_name: name.clone(),
        kind: DeviceKind::Tablet,
        screen: ScreenInfo {
            width_px: 2560,
            height_px: 1600,
            density_dpi: 320,
            rotation_deg: 0,
        },
        app_version: concat!("dev-client ", env!("CARGO_PKG_VERSION")).into(),
    };
    println!("접속 시도: {:?}", addrs);
    let mut s = connect(&identity, fp, &addrs, token.as_deref(), &opts).await?;
    println!(
        "연결됨: {} {}",
        s.host_name,
        if s.newly_paired {
            "(새로 페어링)"
        } else {
            ""
        }
    );

    let addr_strs: Vec<String> = addrs.iter().map(|a| a.to_string()).collect();
    std::fs::write(
        &host_file,
        serde_json::to_string_pretty(&json!({ "fp": fp.to_string(), "addrs": addr_strs }))?,
    )?;

    s.send(ClientMsg::Status {
        battery_pct: Some(80),
        charging: false,
        privilege: PrivilegeMethod::None,
    })?;

    let mut tick = tokio::time::interval(Duration::from_secs(2));
    let mut seq = 0u32;
    loop {
        tokio::select! {
            _ = tick.tick() => {
                seq += 1;
                s.send(ClientMsg::Ping { seq, sent_us: tabula_net::now_us() })?;
            }
            msg = s.recv() => match msg {
                Some(ServerMsg::Pong { seq, sent_us }) => {
                    let rtt = tabula_net::now_us().saturating_sub(sent_us) as f64 / 1000.0;
                    println!("pong #{seq}  RTT {rtt:.1} ms");
                }
                Some(ServerMsg::SetMode(m)) => println!("노트북이 모드 변경: {}", m.as_str()),
                Some(other) => println!("{other:?}"),
                None => { println!("연결 끊김"); break; }
            },
            _ = tokio::signal::ctrl_c() => { s.close().await; break; }
        }
    }
    Ok(())
}
