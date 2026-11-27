//! 데몬 본체: QUIC 서버 + mDNS + D-Bus를 묶음.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use tabula_net::server::{Server, ServerEvent, ServerOptions};
use tabula_net::{mdns, Identity, PairedStore, PairingOffer};
use tabula_proto::Mode;
use tokio::signal::unix::{signal, SignalKind};
use tokio::sync::{mpsc, watch};
use tracing::{info, warn};

use crate::{dbus, dirs, qr, uc};

/// 페어링 QR 유효 시간
pub const PAIRING_TTL: Duration = Duration::from_secs(300);

pub struct App {
    pub server: Server,
    pub port: u16,
    /// UC 컨트롤러가 모드 변화를 봄
    mode: watch::Sender<Mode>,
}

impl App {
    /// 모드를 바꾸고 태블릿과 UC 컨트롤러에 알림.
    pub fn set_mode(&self, mode: Mode) {
        self.server.set_mode(mode);
        self.mode.send_replace(mode);
    }

    /// 새 토큰을 발급하고 QR에 넣을 제안을 만듦.
    pub fn start_pairing(&self) -> PairingOffer {
        let token = self.server.start_pairing(PAIRING_TTL);
        PairingOffer {
            hosts: tabula_net::lan_ipv4_addrs(),
            port: self.port,
            fingerprint: self.server.fingerprint(),
            token,
            host_name: self.server.host_name().to_string(),
        }
    }
}

pub async fn run(port: u16, pair: bool, no_dbus: bool) -> Result<()> {
    let d = dirs()?;
    let identity = Identity::load_or_create(&d.data, "host")?;
    let store = PairedStore::load(&d.config.join("paired.json"))?;
    let host_name = gethostname::gethostname().to_string_lossy().into_owned();

    let (server, mut events) = Server::bind(
        &identity,
        store,
        ServerOptions {
            bind: SocketAddr::from(([0, 0, 0, 0], port)),
            host_name: host_name.clone(),
        },
    )?;
    info!(
        "listening on udp/{} as {host_name} (fingerprint {})",
        server.local_addr()?.port(),
        identity.fingerprint.short()
    );

    let _mdns = match mdns::Advertiser::start(&host_name, port, &identity.fingerprint) {
        Ok(a) => Some(a),
        Err(e) => {
            warn!("mDNS advertising disabled: {e:#}");
            None
        }
    };

    let (mode_tx, mode_rx) = watch::channel(server.mode());
    let app = Arc::new(App {
        server: server.clone(),
        port,
        mode: mode_tx,
    });
    let (uc_tx, uc_rx) = mpsc::unbounded_channel();
    uc::spawn(server.clone(), mode_rx, uc_rx);

    let bus = if no_dbus {
        None
    } else {
        match dbus::serve(app.clone()).await {
            Ok(c) => {
                info!("D-Bus: {} at {}", dbus::NAME, dbus::PATH);
                Some(c)
            }
            Err(e) => {
                warn!("D-Bus unavailable ({e:#}); run with --pair to pair from the terminal");
                None
            }
        }
    };

    if pair {
        qr::print_offer(&app.start_pairing());
    }

    let srv = server.clone();
    tokio::spawn(async move { srv.run().await });

    let mut term = signal(SignalKind::terminate())?;
    loop {
        tokio::select! {
            Some(ev) = events.recv() => {
                log_event(&ev);
                let _ = uc_tx.send(ev.clone());
                if let Some(c) = &bus {
                    if let Err(e) = dbus::notify(c, &ev).await {
                        warn!("D-Bus notify failed: {e:#}");
                    }
                }
            }
            _ = tokio::signal::ctrl_c() => break,
            _ = term.recv() => break,
        }
    }
    info!("shutting down");
    server.shutdown().await;
    Ok(())
}

fn log_event(ev: &ServerEvent) {
    match ev {
        ServerEvent::Status {
            id,
            battery_pct,
            charging,
            privilege,
        } => {
            info!(id = %&id[..8], ?battery_pct, charging, ?privilege, "device status")
        }
        ServerEvent::ScreenChanged { id, screen } => {
            info!(id = %&id[..8], ?screen, "screen changed")
        }
        ServerEvent::PairingRejected { name, addr } => warn!(%name, %addr, "pairing rejected"),
        // 연결·해제·페어링은 tabula-net이 이미 로그를 남김
        _ => {}
    }
}
