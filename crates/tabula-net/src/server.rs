//! 노트북 데몬 쪽 QUIC 서버.
//!
//! 연결 하나 = 기기 하나. 제어 스트림은 클라이언트가 첫 양방향 스트림으로 엶.
//!
//! ```text
//! 태블릿                         노트북
//!   Hello{protocol,...}   ──▶
//!                         ◀──   Welcome{paired}
//!   (paired=false면) Pair{token} ──▶
//!                         ◀──   PairResult{ok}
//!                         ◀──   SetMode(현재 모드)
//!   Ping / Status / ...   ◀─▶   Pong / SetMode / ...
//! ```

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context, Result};
use tabula_proto::{
    ClientMsg, DeviceKind, ErrorCode, InputMsg, Mode, PrivilegeMethod, ScreenInfo, ServerMsg,
    PROTOCOL_VERSION,
};
use tokio::sync::mpsc;
use tracing::{debug, info, warn};

use crate::framing::{read_msg, write_msg};
use crate::identity::{Fingerprint, Identity};
use crate::pairing::{token_eq, PairedDevice, PairedStore};
use crate::tls;

const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
const PAIR_TIMEOUT: Duration = Duration::from_secs(30);
/// Error를 보낸 뒤 태블릿 ack를 기다렸다가 연결을 닫기까지 최대 시간
const ERROR_CLOSE_GRACE: Duration = Duration::from_secs(2);

pub struct ServerOptions {
    pub bind: SocketAddr,
    pub host_name: String,
}

#[derive(Debug, Clone)]
pub struct DeviceInfo {
    /// 인증서 지문 (base64url)
    pub id: String,
    pub name: String,
    pub kind: DeviceKind,
    pub screen: ScreenInfo,
    pub addr: SocketAddr,
}

#[derive(Debug, Clone)]
pub enum ServerEvent {
    Connected(DeviceInfo),
    Disconnected {
        id: String,
        reason: String,
    },
    Paired {
        id: String,
        name: String,
    },
    PairingRejected {
        name: String,
        addr: SocketAddr,
    },
    Status {
        id: String,
        battery_pct: Option<u8>,
        charging: bool,
        privilege: PrivilegeMethod,
    },
    ScreenChanged {
        id: String,
        screen: ScreenInfo,
    },
}

struct PendingPairing {
    token: String,
    expires: Instant,
}

struct Conn {
    info: DeviceInfo,
    tx: mpsc::UnboundedSender<ServerMsg>,
    /// 입력 스트림 송신 큐 (처음 보낼 때 단방향 스트림을 엶)
    input: mpsc::UnboundedSender<InputMsg>,
    quic: quinn::Connection,
}

struct Shared {
    host_name: String,
    store: Mutex<PairedStore>,
    pairing: Mutex<Option<PendingPairing>>,
    mode: Mutex<Mode>,
    /// 연결된 기기 → (정보, 제어 스트림 송신 큐, QUIC 연결)
    conns: Mutex<HashMap<String, Conn>>,
    events: mpsc::UnboundedSender<ServerEvent>,
}

impl Shared {
    fn emit(&self, ev: ServerEvent) {
        let _ = self.events.send(ev);
    }

    /// 토큰이 맞고 안 지났으면 소비(한 번만 씀)하고 true.
    fn consume_token(&self, token: &str) -> bool {
        let mut p = self.pairing.lock().unwrap();
        match p.as_ref() {
            Some(pp) if pp.expires > Instant::now() && token_eq(&pp.token, token) => {
                *p = None;
                true
            }
            _ => false,
        }
    }
}

#[derive(Clone)]
pub struct Server {
    endpoint: quinn::Endpoint,
    shared: Arc<Shared>,
    fingerprint: Fingerprint,
}

impl Server {
    pub fn bind(
        identity: &Identity,
        store: PairedStore,
        opts: ServerOptions,
    ) -> Result<(Server, mpsc::UnboundedReceiver<ServerEvent>)> {
        let cfg = tls::server_config(identity)?;
        let endpoint = quinn::Endpoint::server(cfg, opts.bind)
            .with_context(|| format!("bind UDP {}", opts.bind))?;
        let (tx, rx) = mpsc::unbounded_channel();
        let shared = Arc::new(Shared {
            host_name: opts.host_name,
            store: Mutex::new(store),
            pairing: Mutex::new(None),
            mode: Mutex::new(Mode::Off),
            conns: Mutex::new(HashMap::new()),
            events: tx,
        });
        Ok((
            Server {
                endpoint,
                shared,
                fingerprint: identity.fingerprint,
            },
            rx,
        ))
    }

    pub fn local_addr(&self) -> Result<SocketAddr> {
        Ok(self.endpoint.local_addr()?)
    }

    pub fn fingerprint(&self) -> Fingerprint {
        self.fingerprint
    }

    pub fn host_name(&self) -> &str {
        &self.shared.host_name
    }

    /// 새 일회용 토큰을 발급함. 이전 토큰은 무효가 됨.
    pub fn start_pairing(&self, ttl: Duration) -> String {
        let token = crate::pairing::new_token();
        *self.shared.pairing.lock().unwrap() = Some(PendingPairing {
            token: token.clone(),
            expires: Instant::now() + ttl,
        });
        token
    }

    pub fn cancel_pairing(&self) {
        *self.shared.pairing.lock().unwrap() = None;
    }

    pub fn pairing_active(&self) -> bool {
        matches!(&*self.shared.pairing.lock().unwrap(), Some(p) if p.expires > Instant::now())
    }

    pub fn mode(&self) -> Mode {
        *self.shared.mode.lock().unwrap()
    }

    /// 모드를 바꾸고 연결된 모든 기기에 알림.
    pub fn set_mode(&self, mode: Mode) {
        *self.shared.mode.lock().unwrap() = mode;
        for c in self.shared.conns.lock().unwrap().values() {
            let _ = c.tx.send(ServerMsg::SetMode(mode));
        }
    }

    /// 한 기기에 제어 메시지를 보냄. 연결돼 있지 않으면 false.
    pub fn send(&self, id: &str, msg: ServerMsg) -> bool {
        self.shared
            .conns
            .lock()
            .unwrap()
            .get(id)
            .is_some_and(|c| c.tx.send(msg).is_ok())
    }

    /// 한 기기에 UC 입력을 보냄 (제어와 별개의 우선 스트림). 연결돼 있지 않으면 false.
    pub fn send_input(&self, id: &str, msg: InputMsg) -> bool {
        self.shared
            .conns
            .lock()
            .unwrap()
            .get(id)
            .is_some_and(|c| c.input.send(msg).is_ok())
    }

    pub fn connected(&self) -> Vec<DeviceInfo> {
        self.shared
            .conns
            .lock()
            .unwrap()
            .values()
            .map(|c| c.info.clone())
            .collect()
    }

    pub fn paired_devices(&self) -> Vec<PairedDevice> {
        self.shared.store.lock().unwrap().list().to_vec()
    }

    /// 페어링 해제. 연결돼 있으면 끊음.
    pub fn forget(&self, id_prefix: &str) -> Result<Option<PairedDevice>> {
        let removed = {
            let mut s = self.shared.store.lock().unwrap();
            let r = s.remove_by_prefix(id_prefix);
            if r.is_some() {
                s.save()?;
            }
            r
        };
        if let Some(d) = &removed {
            if let Some(c) = self.shared.conns.lock().unwrap().remove(&d.fingerprint) {
                let _ = c.tx.send(ServerMsg::Error {
                    code: ErrorCode::NotPaired,
                    message: "forgotten by host".into(),
                });
            }
        }
        Ok(removed)
    }

    /// 들어오는 연결을 계속 받음. `close()`하면 끝남.
    pub async fn run(&self) -> Result<()> {
        while let Some(incoming) = self.endpoint.accept().await {
            let shared = self.shared.clone();
            tokio::spawn(async move {
                let addr = incoming.remote_address();
                if let Err(e) = handle(incoming, shared).await {
                    debug!(%addr, "connection ended: {e:#}");
                }
            });
        }
        Ok(())
    }

    pub fn close(&self) {
        self.endpoint.close(0u32.into(), b"bye");
    }

    /// 닫고 태블릿들에 종료 알림이 실제로 나갈 때까지 기다림 (최대 1초).
    /// 그냥 닫고 프로세스가 끝나면 태블릿은 idle timeout(15초)이 지나야 끊긴 걸 앎.
    pub async fn shutdown(&self) {
        self.close();
        let _ = tokio::time::timeout(Duration::from_secs(1), self.endpoint.wait_idle()).await;
    }
}

async fn handle(incoming: quinn::Incoming, shared: Arc<Shared>) -> Result<()> {
    let conn = incoming.await.context("handshake")?;
    let addr = conn.remote_address();
    let peer = tls::peer_fingerprint(&conn).ok_or_else(|| anyhow!("no client certificate"))?;
    let id = peer.to_string();

    let (mut send, mut recv) = tokio::time::timeout(HELLO_TIMEOUT, conn.accept_bi())
        .await
        .context("no control stream")??;

    let hello: ClientMsg = tokio::time::timeout(HELLO_TIMEOUT, read_msg(&mut recv))
        .await
        .context("hello timeout")??
        .ok_or_else(|| anyhow!("closed before hello"))?;
    let ClientMsg::Hello {
        protocol,
        device_name,
        kind,
        screen,
        app_version,
    } = hello
    else {
        bail!("first message was not Hello");
    };

    if protocol != PROTOCOL_VERSION {
        write_msg(
            &mut send,
            &ServerMsg::Error {
                code: ErrorCode::IncompatibleVersion,
                message: format!("host speaks {PROTOCOL_VERSION}, device speaks {protocol}"),
            },
        )
        .await?;
        let _ = send.finish();
        conn.closed().await;
        bail!("protocol mismatch ({protocol})");
    }

    let paired = shared.store.lock().unwrap().get(&peer).is_some();
    write_msg(
        &mut send,
        &ServerMsg::Welcome {
            protocol: PROTOCOL_VERSION,
            host_name: shared.host_name.clone(),
            paired,
        },
    )
    .await?;

    if !paired {
        let msg: Option<ClientMsg> = tokio::time::timeout(PAIR_TIMEOUT, read_msg(&mut recv))
            .await
            .context("pair timeout")??;
        let ok = matches!(&msg, Some(ClientMsg::Pair { token }) if shared.consume_token(token));
        write_msg(&mut send, &ServerMsg::PairResult { ok }).await?;
        if !ok {
            warn!(%addr, name = %device_name, "pairing rejected");
            shared.emit(ServerEvent::PairingRejected {
                name: device_name,
                addr,
            });
            let _ = send.finish();
            conn.closed().await;
            return Ok(());
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        {
            let mut s = shared.store.lock().unwrap();
            s.upsert(PairedDevice {
                fingerprint: id.clone(),
                name: device_name.clone(),
                kind,
                paired_at: now,
            });
            s.save()?;
        }
        info!(name = %device_name, id = %peer.short(), "paired");
        shared.emit(ServerEvent::Paired {
            id: id.clone(),
            name: device_name.clone(),
        });
    }

    let info = DeviceInfo {
        id: id.clone(),
        name: device_name.clone(),
        kind,
        screen,
        addr,
    };
    info!(name = %device_name, %addr, app = %app_version, "connected");

    // 쓰기는 전용 태스크로: 응답(Pong)과 데몬 쪽 명령(SetMode)이 한 큐로 감
    let (tx, mut rx) = mpsc::unbounded_channel::<ServerMsg>();
    let _ = tx.send(ServerMsg::SetMode(*shared.mode.lock().unwrap()));
    let (input_tx, input_rx) = mpsc::unbounded_channel::<InputMsg>();
    tokio::spawn(input_writer(conn.clone(), input_rx));
    // 같은 기기가 다시 붙으면 (와이파이 전환 등) 예전 연결은 닫음
    let old = shared.conns.lock().unwrap().insert(
        id.clone(),
        Conn {
            info: info.clone(),
            tx: tx.clone(),
            input: input_tx,
            quic: conn.clone(),
        },
    );
    if let Some(old) = old {
        old.quic
            .close(1u32.into(), b"replaced by a newer connection");
    }
    shared.emit(ServerEvent::Connected(info));

    let quic = conn.clone();
    let writer = tokio::spawn(async move {
        let mut fatal = false;
        while let Some(m) = rx.recv().await {
            fatal = matches!(m, ServerMsg::Error { .. });
            if write_msg(&mut send, &m).await.is_err() || fatal {
                break;
            }
        }
        let _ = send.finish();
        if fatal {
            // 태블릿이 Error를 받은 다음에 닫음 (바로 닫으면 메시지가 유실될 수 있음).
            // 안 닫으면 forget된 기기가 협조할 때까지 연결이 살아 있음.
            let _ = tokio::time::timeout(ERROR_CLOSE_GRACE, send.stopped()).await;
            quic.close(2u32.into(), b"error");
        }
    });

    let reason = loop {
        match read_msg::<ClientMsg>(&mut recv).await {
            Ok(Some(ClientMsg::Ping { seq, sent_us })) => {
                let _ = tx.send(ServerMsg::Pong { seq, sent_us });
            }
            Ok(Some(ClientMsg::Status {
                battery_pct,
                charging,
                privilege,
            })) => {
                shared.emit(ServerEvent::Status {
                    id: id.clone(),
                    battery_pct,
                    charging,
                    privilege,
                });
            }
            Ok(Some(ClientMsg::ScreenChanged(screen))) => {
                if let Some(c) = shared.conns.lock().unwrap().get_mut(&id) {
                    c.info.screen = screen;
                }
                shared.emit(ServerEvent::ScreenChanged {
                    id: id.clone(),
                    screen,
                });
            }
            Ok(Some(ClientMsg::Bye)) | Ok(None) => break "closed by device".to_string(),
            Ok(Some(other)) => debug!(?other, "ignored message"),
            Err(e) => break format!("{e:#}"),
        }
    };

    {
        // 새 연결로 교체된 경우엔 그 항목을 지우면 안 됨
        let mut conns = shared.conns.lock().unwrap();
        if conns
            .get(&id)
            .is_some_and(|c| c.quic.stable_id() == conn.stable_id())
        {
            conns.remove(&id);
        }
    }
    drop(tx);
    let _ = writer.await;
    info!(name = %device_name, %reason, "disconnected");
    shared.emit(ServerEvent::Disconnected { id, reason });
    Ok(())
}

/// UC 입력을 단방향 스트림 하나로 보냄. 제어 스트림보다 우선순위를 높게 둬서 영상·클립보드가
/// 생겨도 입력이 먼저 나가게 함. 스트림은 첫 입력 때 엶.
async fn input_writer(conn: quinn::Connection, mut rx: mpsc::UnboundedReceiver<InputMsg>) {
    let Some(first) = rx.recv().await else {
        return;
    };
    let mut send = match conn.open_uni().await {
        Ok(s) => s,
        Err(e) => {
            debug!("open input stream: {e}");
            return;
        }
    };
    let _ = send.set_priority(10);
    let mut next = Some(first);
    while let Some(m) = next {
        if let Err(e) = write_msg(&mut send, &m).await {
            debug!("input stream: {e:#}");
            return;
        }
        next = rx.recv().await;
    }
    let _ = send.finish();
}
