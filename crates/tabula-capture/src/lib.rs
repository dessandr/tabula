//! 입력 캡처: InputCapture 포털(ashpd) + libei(reis).
//!
//! 노트북 화면 오른쪽 끝에 경계(barrier)를 두고, 커서가 닿으면 그때부터 마우스·키보드
//! 입력을 노트북 대신 받아서 [`CaptureEvent`]로 넘김 (설계 문서 "UC 상세" 1–2단계).
//!
//! 세션을 처음 만들 때 그놈이 허용 창을 띄움. 이 노트북 포털(InputCapture v1)은 권한을
//! 기억하지 못해서 세션마다 창이 뜨니까, 데몬은 세션 하나를 오래 들고 있고 켜고 끄기만 함.
//! 시험용 예제: `cargo run -p tabula-capture --example capture_probe`

use std::os::unix::net::UnixStream;

use anyhow::{anyhow, Context, Result};
use ashpd::desktop::input_capture::{
    Barrier, BarrierID, Capabilities, CreateSessionOptions, InputCapture, ReleaseOptions,
};
use futures_util::StreamExt;
use reis::ei;
use reis::event::{DeviceCapability, EiEvent};
use tabula_uc::Input;
use tokio::sync::{mpsc, oneshot};
use tracing::{debug, info, warn};

#[derive(Debug, Clone, PartialEq)]
pub enum CaptureEvent {
    /// 커서가 경계에 닿아서 가로채기 시작. `cursor`는 그 순간 노트북 화면 좌표
    Activated { cursor: (f32, f32) },
    /// 가로채기가 끝남 (우리가 돌려줬거나 포털이 끝냄)
    Deactivated,
    /// 가로챈 입력
    Input(Input),
}

enum Cmd {
    Enable,
    Disable,
    /// 노트북으로 돌려주고 커서를 (x, y)에 둠
    Release {
        cursor: (f64, f64),
    },
}

/// 열린 캡처 세션. 버리면 세션도 닫힘.
pub struct Capture {
    cmd: mpsc::UnboundedSender<Cmd>,
    /// 경계의 x (노트북 화면 오른쪽 끝)
    pub edge_x: i32,
}

impl Capture {
    /// 세션을 만들고(필요하면 허용 창) 오른쪽 끝에 경계를 세움. 켜는 건 [`Capture::enable`].
    pub async fn open() -> Result<(Capture, mpsc::UnboundedReceiver<CaptureEvent>)> {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let (ready_tx, ready_rx) = oneshot::channel();
        // libei(reis) 쪽 객체 일부가 Send가 아니라서 전용 스레드의 단일 스레드 런타임에서 돌림
        std::thread::Builder::new()
            .name("tabula-capture".into())
            .spawn(move || {
                let rt = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => rt,
                    Err(e) => {
                        let _ = ready_tx.send(Err(anyhow!("capture runtime: {e}")));
                        return;
                    }
                };
                if let Err(e) = rt.block_on(run(cmd_rx, ev_tx, ready_tx)) {
                    warn!("input capture ended: {e:#}");
                }
            })
            .context("spawn capture thread")?;
        let edge_x = ready_rx
            .await
            .map_err(|_| anyhow!("capture task died during setup"))??;
        Ok((
            Capture {
                cmd: cmd_tx,
                edge_x,
            },
            ev_rx,
        ))
    }

    /// 경계를 켬 (커서가 닿으면 가로챔)
    pub fn enable(&self) {
        let _ = self.cmd.send(Cmd::Enable);
    }

    /// 경계를 끔. 가로채는 중이면 그것도 끝남
    pub fn disable(&self) {
        let _ = self.cmd.send(Cmd::Disable);
    }

    /// 노트북으로 돌려줌. 커서는 경계 바로 왼쪽, 높이 `y`에 둠
    pub fn release(&self, y: f32) {
        let _ = self.cmd.send(Cmd::Release {
            cursor: ((self.edge_x - RELEASE_GAP) as f64, y as f64),
        });
    }
}

/// 돌려줄 때 경계에서 이만큼(px) 왼쪽에 커서를 둠 (바로 다시 가로채지 않게)
const RELEASE_GAP: i32 = 40;

async fn run(
    mut cmd: mpsc::UnboundedReceiver<Cmd>,
    events: mpsc::UnboundedSender<CaptureEvent>,
    ready: oneshot::Sender<Result<i32>>,
) -> Result<()> {
    let ic = match InputCapture::new()
        .await
        .context("InputCapture portal unavailable")
    {
        Ok(ic) => ic,
        Err(e) => return fail(ready, e),
    };
    let setup = async {
        info!("creating input capture session (GNOME may ask for permission)");
        let (session, caps) = ic
            .create_session(
                None,
                CreateSessionOptions::default()
                    .set_capabilities(Capabilities::KEYBOARD | Capabilities::POINTER),
            )
            .await
            .context("input capture permission denied or failed")?;
        debug!(?caps, "input capture session");

        let zones = ic.zones(&session, Default::default()).await?.response()?;
        let right = zones
            .regions()
            .iter()
            .max_by_key(|r| r.x_offset() + r.width() as i32)
            .ok_or_else(|| anyhow!("no screen zones"))?;
        let edge = right.x_offset() + right.width() as i32;
        let (y1, y2) = (
            right.y_offset(),
            right.y_offset() + right.height() as i32 - 1,
        );
        let id = BarrierID::new(1).expect("non-zero");
        let mut edge_x = None;
        // 구현마다 픽셀 사이(edge)를 받는지 마지막 픽셀(edge-1)을 받는지 달라서 둘 다 해봄
        for x in [edge, edge - 1] {
            let resp = ic
                .set_pointer_barriers(
                    &session,
                    &[Barrier::new(id, (x, y1, x, y2))],
                    zones.zone_set(),
                    Default::default(),
                )
                .await?
                .response()?;
            if resp.failed_barriers().is_empty() {
                edge_x = Some(x);
                break;
            }
        }
        let edge_x = edge_x.ok_or_else(|| anyhow!("could not place the right-edge barrier"))?;

        let fd = ic.connect_to_eis(&session, Default::default()).await?;
        let ctx = ei::Context::new(UnixStream::from(fd))?;
        let (conn, ei_events) = ctx
            .handshake_tokio("tabulad", ei::handshake::ContextType::Receiver)
            .await
            .map_err(|e| anyhow!("libei handshake: {e:?}"))?;
        info!(edge_x, y1, y2, "input capture ready (right edge)");
        anyhow::Ok((session, ctx, conn, ei_events, edge_x))
    };
    let (session, ctx, _conn, mut ei_events, edge_x) = match setup.await {
        Ok(v) => v,
        Err(e) => return fail(ready, e),
    };
    let subscribe = async {
        anyhow::Ok((
            ic.receive_activated().await?,
            ic.receive_deactivated().await?,
            ic.receive_disabled().await?,
        ))
    };
    let (mut activated, mut deactivated, mut disabled) = match subscribe.await {
        Ok(v) => v,
        Err(e) => return fail(ready, e),
    };
    let _ = ready.send(Ok(edge_x));

    let mut want_enabled = false;
    let mut activation: Option<u32> = None;
    // 같은 frame 안에 칸 단위 휠이 있으면 부드러운 스크롤은 버림 (마우스 휠 이중 처리 방지)
    let mut frame_scroll: (f32, f32) = (0.0, 0.0);
    let mut frame_discrete = false;
    let emit = |ev: CaptureEvent| events.send(ev).is_ok();

    loop {
        tokio::select! {
            c = cmd.recv() => match c {
                None => break, // Capture를 버림
                Some(Cmd::Enable) => {
                    want_enabled = true;
                    ic.enable(&session, Default::default()).await?;
                }
                Some(Cmd::Disable) => {
                    want_enabled = false;
                    ic.disable(&session, Default::default()).await?;
                    if activation.take().is_some() {
                        emit(CaptureEvent::Deactivated);
                    }
                }
                Some(Cmd::Release { cursor }) => {
                    let id = activation.take();
                    ic.release(
                        &session,
                        ReleaseOptions::default()
                            .set_activation_id(id)
                            .set_cursor_position(cursor),
                    )
                    .await?;
                    if id.is_some() {
                        emit(CaptureEvent::Deactivated);
                    }
                }
            },
            Some(a) = activated.next() => {
                activation = a.activation_id();
                let cursor = a.cursor_position().unwrap_or((edge_x as f32, 0.0));
                debug!(?cursor, "captured");
                if !emit(CaptureEvent::Activated { cursor }) {
                    break;
                }
            }
            Some(d) = deactivated.next() => {
                // 우리가 release한 거면 이미 알렸음
                if activation.is_some() && activation == d.activation_id() {
                    activation = None;
                    emit(CaptureEvent::Deactivated);
                }
            }
            Some(_) = disabled.next() => {
                if activation.take().is_some() {
                    emit(CaptureEvent::Deactivated);
                }
                if want_enabled {
                    warn!("portal disabled input capture; re-enabling");
                    ic.enable(&session, Default::default()).await?;
                }
            }
            ev = ei_events.next() => {
                let ev = match ev {
                    None => return Err(anyhow!("libei connection closed")),
                    Some(Err(e)) => return Err(anyhow!("libei: {e:?}")),
                    Some(Ok(ev)) => ev,
                };
                let input = match ev {
                    EiEvent::SeatAdded(s) => {
                        s.seat.bind_capabilities(
                            DeviceCapability::Pointer
                                | DeviceCapability::PointerAbsolute
                                | DeviceCapability::Keyboard
                                | DeviceCapability::Scroll
                                | DeviceCapability::Button,
                        );
                        let _ = ctx.flush();
                        None
                    }
                    EiEvent::PointerMotion(m) => Some(Input::Motion { dx: m.dx, dy: m.dy }),
                    EiEvent::Button(b) => Some(Input::Button {
                        code: b.button,
                        pressed: b.state == ei::button::ButtonState::Press,
                    }),
                    EiEvent::ScrollDiscrete(s) => {
                        frame_discrete = true;
                        Some(Input::ScrollDiscrete { dx: s.discrete_dx, dy: s.discrete_dy })
                    }
                    EiEvent::ScrollDelta(s) => {
                        frame_scroll.0 += s.dx;
                        frame_scroll.1 += s.dy;
                        None
                    }
                    EiEvent::KeyboardKey(k) => Some(Input::Key {
                        code: k.key,
                        pressed: k.state == ei::keyboard::KeyState::Press,
                    }),
                    EiEvent::Frame(_) => {
                        let (dx, dy) = std::mem::take(&mut frame_scroll);
                        let had_discrete = std::mem::take(&mut frame_discrete);
                        (!had_discrete && (dx != 0.0 || dy != 0.0)).then_some(Input::Scroll { dx, dy })
                    }
                    _ => None,
                };
                // 가로채는 중이 아닐 때 오는 건 버림
                if let Some(i) = input.filter(|_| activation.is_some()) {
                    if !emit(CaptureEvent::Input(i)) {
                        break;
                    }
                }
            }
        }
    }
    let _ = ic.disable(&session, Default::default()).await;
    let _ = session.close().await;
    Ok(())
}

fn fail(ready: oneshot::Sender<Result<i32>>, e: anyhow::Error) -> Result<()> {
    let msg = format!("{e:#}");
    let _ = ready.send(Err(e));
    Err(anyhow!(msg))
}
