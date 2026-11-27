//! 세션 버스 인터페이스 `org.tabula.Daemon1`.
//! GNOME Shell 확장과 `tabulad pair/status/mode` CLI가 이걸로 데몬을 조종함.
//!
//! ```text
//! 서비스  org.tabula.Daemon
//! 경로    /org/tabula/Daemon
//! 속성    Mode (s: off|uc|sidecar), PairingActive (b), Fingerprint (s)
//! 메서드  SetMode(s), StartPairing() -> s(URI), CancelPairing(),
//!         Devices() -> a(sssb) (id, 이름, 종류, 연결됨), Forget(s) -> b
//! 시그널  DevicesChanged(), Paired(s id, s name)
//! ```

use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use futures_util::StreamExt;
use tabula_net::server::ServerEvent;
use tabula_net::PairingOffer;
use tabula_proto::Mode;
use zbus::fdo;
use zbus::object_server::SignalEmitter;

use crate::app::{App, PAIRING_TTL};
use crate::qr;

pub const NAME: &str = "org.tabula.Daemon";
pub const PATH: &str = "/org/tabula/Daemon";

pub struct DaemonIface {
    app: Arc<App>,
}

#[zbus::interface(name = "org.tabula.Daemon1")]
impl DaemonIface {
    #[zbus(property)]
    fn mode(&self) -> String {
        self.app.server.mode().as_str().to_string()
    }

    #[zbus(property)]
    fn pairing_active(&self) -> bool {
        self.app.server.pairing_active()
    }

    #[zbus(property)]
    fn fingerprint(&self) -> String {
        self.app.server.fingerprint().to_string()
    }

    async fn set_mode(
        &self,
        mode: &str,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> fdo::Result<()> {
        let m = Mode::parse(mode)
            .ok_or_else(|| fdo::Error::InvalidArgs(format!("unknown mode `{mode}`")))?;
        self.app.server.set_mode(m);
        tracing::info!("mode -> {}", m.as_str());
        self.mode_changed(&emitter).await?;
        Ok(())
    }

    async fn start_pairing(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> fdo::Result<String> {
        let offer = self.app.start_pairing();
        self.pairing_active_changed(&emitter).await?;
        // 만료되면 속성 변경 알림
        let emitter = emitter.to_owned();
        tokio::spawn(async move {
            tokio::time::sleep(PAIRING_TTL + Duration::from_secs(1)).await;
            if let Ok(iface) = emitter
                .connection()
                .object_server()
                .interface::<_, DaemonIface>(PATH)
                .await
            {
                let _ = iface
                    .get()
                    .await
                    .pairing_active_changed(iface.signal_emitter())
                    .await;
            }
        });
        Ok(offer.to_uri())
    }

    async fn cancel_pairing(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> fdo::Result<()> {
        self.app.server.cancel_pairing();
        self.pairing_active_changed(&emitter).await?;
        Ok(())
    }

    /// (id, 이름, 종류, 연결됨)
    fn devices(&self) -> Vec<(String, String, String, bool)> {
        let connected: Vec<String> = self
            .app
            .server
            .connected()
            .into_iter()
            .map(|d| d.id)
            .collect();
        self.app
            .server
            .paired_devices()
            .into_iter()
            .map(|d| {
                let on = connected.contains(&d.fingerprint);
                (
                    d.fingerprint,
                    d.name,
                    format!("{:?}", d.kind).to_lowercase(),
                    on,
                )
            })
            .collect()
    }

    async fn forget(
        &self,
        id_prefix: &str,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
    ) -> fdo::Result<bool> {
        if id_prefix.len() < 4 {
            return Err(fdo::Error::InvalidArgs("id prefix too short".into()));
        }
        let removed = self
            .app
            .server
            .forget(id_prefix)
            .map_err(|e| fdo::Error::Failed(format!("{e:#}")))?;
        if removed.is_some() {
            Self::devices_changed(&emitter).await?;
        }
        Ok(removed.is_some())
    }

    #[zbus(signal)]
    async fn devices_changed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn paired(emitter: &SignalEmitter<'_>, id: &str, name: &str) -> zbus::Result<()>;
}

pub async fn serve(app: Arc<App>) -> Result<zbus::Connection> {
    let conn = zbus::connection::Builder::session()?
        .name(NAME)?
        .serve_at(PATH, DaemonIface { app })?
        .build()
        .await
        .context("connect to the session bus / claim org.tabula.Daemon (already running?)")?;
    Ok(conn)
}

/// 서버 이벤트를 D-Bus 시그널로 내보냄.
pub async fn notify(conn: &zbus::Connection, ev: &ServerEvent) -> Result<()> {
    let iface = conn
        .object_server()
        .interface::<_, DaemonIface>(PATH)
        .await?;
    let em = iface.signal_emitter();
    match ev {
        ServerEvent::Paired { id, name } => {
            DaemonIface::paired(em, id, name).await?;
            iface.get().await.pairing_active_changed(em).await?;
            DaemonIface::devices_changed(em).await?;
        }
        ServerEvent::Connected(_) | ServerEvent::Disconnected { .. } => {
            DaemonIface::devices_changed(em).await?;
        }
        _ => {}
    }
    Ok(())
}

// ───────────────────────────── CLI 쪽 프록시 ─────────────────────────────

#[zbus::proxy(
    interface = "org.tabula.Daemon1",
    default_service = "org.tabula.Daemon",
    default_path = "/org/tabula/Daemon"
)]
trait Daemon {
    #[zbus(property)]
    fn mode(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn pairing_active(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn fingerprint(&self) -> zbus::Result<String>;
    fn set_mode(&self, mode: &str) -> zbus::Result<()>;
    fn start_pairing(&self) -> zbus::Result<String>;
    fn cancel_pairing(&self) -> zbus::Result<()>;
    fn devices(&self) -> zbus::Result<Vec<(String, String, String, bool)>>;
    fn forget(&self, id_prefix: &str) -> zbus::Result<bool>;
    #[zbus(signal)]
    fn paired(&self, id: &str, name: &str) -> zbus::Result<()>;
}

async fn proxy() -> Result<DaemonProxy<'static>> {
    let conn = zbus::Connection::session()
        .await
        .context("no session bus")?;
    let p = DaemonProxy::new(&conn).await?;
    // 데몬이 없으면 첫 호출에서 ServiceUnknown이 나니까 미리 확인
    let dbus = zbus::fdo::DBusProxy::new(&conn).await?;
    if !dbus.name_has_owner(NAME.try_into()?).await? {
        bail!("tabulad is not running — start it with `tabulad run` (or the systemd user service)");
    }
    Ok(p)
}

pub async fn cli_pair() -> Result<()> {
    let p = proxy().await?;
    let mut paired = p.receive_paired().await?;
    let uri = p.start_pairing().await?;
    qr::print_offer(&PairingOffer::from_uri(&uri)?);
    println!("기다리는 중... (Ctrl+C로 취소)");
    tokio::select! {
        Some(sig) = paired.next() => {
            let a = sig.args()?;
            println!("페어링 완료: {} ({})", a.name, &a.id[..8]);
        }
        _ = tokio::time::sleep(PAIRING_TTL) => println!("시간 초과. 다시 `tabulad pair` 해줘."),
        _ = tokio::signal::ctrl_c() => {
            p.cancel_pairing().await?;
            println!("취소함");
        }
    }
    Ok(())
}

pub async fn cli_status() -> Result<()> {
    let p = proxy().await?;
    println!("모드        {}", p.mode().await?);
    println!(
        "페어링 대기 {}",
        if p.pairing_active().await? {
            "예"
        } else {
            "아니오"
        }
    );
    println!("호스트 지문 {}", &p.fingerprint().await?[..8]);
    print_devices(p.devices().await?);
    Ok(())
}

pub async fn cli_set_mode(mode: &str) -> Result<()> {
    proxy().await?.set_mode(mode).await?;
    println!("모드 → {mode}");
    Ok(())
}

pub async fn cli_devices() -> Result<()> {
    print_devices(proxy().await?.devices().await?);
    Ok(())
}

pub async fn cli_forget(id: &str) -> Result<()> {
    if proxy().await?.forget(id).await? {
        println!("페어링 해제함: {id}");
    } else {
        println!("그런 기기 없음: {id}");
    }
    Ok(())
}

fn print_devices(list: Vec<(String, String, String, bool)>) {
    if list.is_empty() {
        println!("페어링된 기기 없음 (`tabulad pair`로 추가)");
        return;
    }
    println!("{:<10} {:<8} {:<6} 이름", "ID", "종류", "상태");
    for (id, name, kind, on) in list {
        println!(
            "{:<10} {:<8} {:<6} {}",
            &id[..8],
            kind,
            if on { "연결" } else { "-" },
            name
        );
    }
}
