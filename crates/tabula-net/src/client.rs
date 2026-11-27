//! 태블릿 쪽 클라이언트. 안드 앱은 이걸 `tabula-mobile`(uniffi)로 감싸서 씀.
//! `tabulad dev-client`도 이걸로 가짜 태블릿 역할을 함.

use std::net::SocketAddr;
use std::time::Duration;

use anyhow::{anyhow, Context};
use tabula_proto::{
    ClientMsg, DeviceKind, ErrorCode, InputMsg, ScreenInfo, ServerMsg, PROTOCOL_VERSION,
};
use tokio::sync::mpsc;
use tracing::debug;

use crate::framing::{read_msg, write_msg};
use crate::identity::{Fingerprint, Identity};
use crate::tls;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
/// `close()`에서 Bye 전달과 연결 종료 알림을 각각 기다리는 최대 시간
const CLOSE_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Debug, Clone)]
pub struct ClientOptions {
    pub device_name: String,
    pub kind: DeviceKind,
    pub screen: ScreenInfo,
    pub app_version: String,
}

#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    #[error("could not reach the host on any address")]
    Unreachable,
    #[error("the host rejected the pairing token (expired or already used)")]
    PairingRejected,
    #[error("this device is not paired with the host; scan a new QR code")]
    NotPaired,
    #[error("version mismatch: {0}")]
    Version(String),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

pub struct Session {
    pub conn: quinn::Connection,
    pub host_name: String,
    /// 이번 연결에서 새로 페어링됐는지
    pub newly_paired: bool,
    tx: mpsc::UnboundedSender<ClientMsg>,
    rx: mpsc::UnboundedReceiver<ServerMsg>,
    input_rx: Option<mpsc::UnboundedReceiver<InputMsg>>,
    writer: tokio::task::JoinHandle<()>,
    endpoint: quinn::Endpoint,
}

impl Session {
    pub fn send(&self, msg: ClientMsg) -> Result<(), ClientError> {
        self.tx
            .send(msg)
            .map_err(|_| ClientError::Other(anyhow!("connection closed")))
    }

    /// UC 입력 수신기를 가져감 (한 번만). 제어 메시지(`recv`)와 따로 `select!`할 수 있게 분리함.
    pub fn take_input(&mut self) -> Option<mpsc::UnboundedReceiver<InputMsg>> {
        self.input_rx.take()
    }

    /// 노트북에서 온 다음 메시지. 연결이 끊기면 `None`.
    pub async fn recv(&mut self) -> Option<ServerMsg> {
        self.rx.recv().await
    }

    /// Bye가 노트북에 닿은 걸 확인하고 연결을 닫음.
    /// 그냥 끊고 프로세스가 끝나면 종료 알림이 안 나가서, 노트북은 idle timeout(15초)이
    /// 지나야 끊긴 걸 앎.
    pub async fn close(self) {
        let _ = self.tx.send(ClientMsg::Bye);
        // writer가 Bye를 쓰고 스트림을 finish한 뒤 노트북의 ack까지 기다림
        let _ = tokio::time::timeout(CLOSE_TIMEOUT, self.writer).await;
        self.conn.close(0u32.into(), b"bye");
        // CONNECTION_CLOSE 프레임이 실제로 나갈 때까지
        let _ = tokio::time::timeout(CLOSE_TIMEOUT, self.endpoint.wait_idle()).await;
    }
}

/// `addrs`를 차례로 시도해서 지문이 `host_fp`인 노트북에 붙음.
/// 처음 페어링이면 `pair_token`(QR의 `t`)을 넘김.
pub async fn connect(
    identity: &Identity,
    host_fp: Fingerprint,
    addrs: &[SocketAddr],
    pair_token: Option<&str>,
    opts: &ClientOptions,
) -> Result<Session, ClientError> {
    let cfg = tls::client_config(identity, host_fp)?;
    let mut last_err = None;
    for addr in addrs {
        let bind: SocketAddr = if addr.is_ipv4() {
            "0.0.0.0:0".parse().unwrap()
        } else {
            "[::]:0".parse().unwrap()
        };
        let mut endpoint = quinn::Endpoint::client(bind).context("client endpoint")?;
        endpoint.set_default_client_config(cfg.clone());
        let connecting = match endpoint.connect(*addr, tls::SERVER_NAME) {
            Ok(c) => c,
            Err(e) => {
                last_err = Some(anyhow!(e));
                continue;
            }
        };
        match tokio::time::timeout(CONNECT_TIMEOUT, connecting).await {
            Ok(Ok(conn)) => return handshake(endpoint, conn, pair_token, opts).await,
            Ok(Err(e)) => {
                debug!(%addr, "connect failed: {e}");
                last_err = Some(anyhow!(e));
            }
            Err(_) => debug!(%addr, "connect timed out"),
        }
    }
    match last_err {
        Some(e) if e.to_string().contains("certificate") => {
            Err(ClientError::Other(e.context("host fingerprint mismatch")))
        }
        _ => Err(ClientError::Unreachable),
    }
}

async fn handshake(
    endpoint: quinn::Endpoint,
    conn: quinn::Connection,
    pair_token: Option<&str>,
    opts: &ClientOptions,
) -> Result<Session, ClientError> {
    let (mut send, mut recv) = conn.open_bi().await.context("open control stream")?;
    write_msg(
        &mut send,
        &ClientMsg::Hello {
            protocol: PROTOCOL_VERSION,
            device_name: opts.device_name.clone(),
            kind: opts.kind,
            screen: opts.screen,
            app_version: opts.app_version.clone(),
        },
    )
    .await?;

    let reply = next(&mut recv).await?;
    let (host_name, paired) = match reply {
        ServerMsg::Welcome {
            host_name, paired, ..
        } => (host_name, paired),
        ServerMsg::Error {
            code: ErrorCode::IncompatibleVersion,
            message,
        } => return Err(ClientError::Version(message)),
        other => return Err(anyhow!("unexpected reply: {other:?}").into()),
    };

    let mut newly_paired = false;
    if !paired {
        let Some(token) = pair_token else {
            conn.close(0u32.into(), b"not paired");
            return Err(ClientError::NotPaired);
        };
        write_msg(
            &mut send,
            &ClientMsg::Pair {
                token: token.to_string(),
            },
        )
        .await?;
        match next(&mut recv).await? {
            ServerMsg::PairResult { ok: true } => newly_paired = true,
            ServerMsg::PairResult { ok: false } => return Err(ClientError::PairingRejected),
            other => return Err(anyhow!("unexpected reply: {other:?}").into()),
        }
    }

    let (tx, mut out_rx) = mpsc::unbounded_channel::<ClientMsg>();
    let (in_tx, rx) = mpsc::unbounded_channel::<ServerMsg>();

    let writer = tokio::spawn(async move {
        let mut bye = false;
        while let Some(m) = out_rx.recv().await {
            bye = matches!(m, ClientMsg::Bye);
            if write_msg(&mut send, &m).await.is_err() || bye {
                break;
            }
        }
        let _ = send.finish();
        if bye {
            // 노트북이 Bye까지 다 받았다고 ack하면 끝남
            let _ = send.stopped().await;
        }
    });
    tokio::spawn(async move {
        while let Ok(Some(m)) = read_msg::<ServerMsg>(&mut recv).await {
            if in_tx.send(m).is_err() {
                break;
            }
        }
    });
    // 노트북이 여는 입력 스트림(단방향)을 받음
    let (input_tx, input_rx) = mpsc::unbounded_channel::<InputMsg>();
    let input_conn = conn.clone();
    tokio::spawn(async move {
        while let Ok(mut recv) = input_conn.accept_uni().await {
            let input_tx = input_tx.clone();
            tokio::spawn(async move {
                while let Ok(Some(m)) = read_msg::<InputMsg>(&mut recv).await {
                    if input_tx.send(m).is_err() {
                        break;
                    }
                }
            });
        }
    });

    Ok(Session {
        conn,
        host_name,
        newly_paired,
        tx,
        rx,
        input_rx: Some(input_rx),
        writer,
        endpoint,
    })
}

async fn next(recv: &mut quinn::RecvStream) -> Result<ServerMsg, ClientError> {
    tokio::time::timeout(REPLY_TIMEOUT, read_msg::<ServerMsg>(recv))
        .await
        .map_err(|_| anyhow!("host did not reply"))??
        .ok_or_else(|| anyhow!("host closed the control stream").into())
}
