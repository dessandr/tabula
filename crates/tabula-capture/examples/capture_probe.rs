//! UC 가능성 시험 (노트북 쪽): 화면 오른쪽 끝에 경계를 두고, 커서가 닿으면 입력을 가로채서 찍어봄.
//!
//! ```text
//! cargo run -p tabula-capture --example capture_probe
//! ```
//!
//! 처음 실행하면 그놈이 "입력 캡처 허용" 창을 띄우니 허용해야 함.
//! 가로챈 동안은 가상의 태블릿(폭 W 카운트) 위 추정 커서 x̂를 들고 있다가, 왼쪽 벽에
//! 붙은 채로 P 카운트를 더 밀면 노트북으로 돌려줌 (설계 문서의 데드레코닝 복귀 (c)).
//!
//! 안전장치: Esc, 왼쪽으로 더 밀기, 가로챈 지 10초 중 먼저 오는 걸로 돌려줌. 전체 실행은 3분.

use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use ashpd::desktop::input_capture::{
    Barrier, BarrierID, Capabilities, CreateSessionOptions, InputCapture, ReleaseOptions,
    StartOptions,
};
use futures_util::StreamExt;
use reis::ei;
use reis::event::{DeviceCapability, EiEvent};

/// 가로챈 상태로 버티는 최대 시간 (시험용 안전장치)
const HOLD_MAX: Duration = Duration::from_secs(10);
/// 프로그램 전체 실행 시간
const RUN_MAX: Duration = Duration::from_secs(180);
/// 가상 태블릿 폭 (이동 카운트 단위)
const W: f32 = 2000.0;
/// 왼쪽 벽에 붙은 뒤 이만큼 더 밀면 복귀
const P: f32 = 300.0;
/// evdev KEY_ESC
const KEY_ESC: u32 = 1;

macro_rules! say {
    ($t0:expr, $($arg:tt)*) => {
        println!("[{:7.3}] {}", $t0.elapsed().as_secs_f64(), format!($($arg)*))
    };
}

/// 가로챈 동안의 상태
struct Active {
    id: Option<u32>,
    since: Instant,
    /// 가로챈 순간 노트북 커서 위치
    cursor: (f32, f32),
    /// 가상 태블릿 위 추정 x (진입하면 왼쪽 벽 = 0)
    x_hat: f32,
    /// 왼쪽 벽에 붙은 뒤 더 민 양
    push: f32,
    motions: u32,
    sum_dx: f32,
    sum_dy: f32,
}

#[tokio::main]
async fn main() -> Result<()> {
    let t0 = Instant::now();
    let ic = InputCapture::new()
        .await
        .context("InputCapture 포털에 못 붙음")?;
    say!(t0, "포털 InputCapture 버전 {}", ic.version());
    say!(t0, "지원 기능: {:?}", ic.supported_capabilities().await?);

    // ── 1. 세션 (여기서 그놈 허용 창이 뜸) ──
    let caps = Capabilities::KEYBOARD | Capabilities::POINTER;
    say!(
        t0,
        "세션 만드는 중... 노트북 화면에 허용 창이 뜨면 허용해 주세요"
    );
    let session = match ic.create_session2(Default::default()).await {
        Ok(session) => {
            let resp = ic
                .start(
                    &session,
                    None,
                    StartOptions::default().set_capabilities(caps),
                )
                .await?
                .response()?;
            say!(
                t0,
                "v2 세션: 기능={:?} 권한 복원 토큰={:?}",
                resp.capabilities(),
                resp.restore_token()
            );
            session
        }
        Err(ashpd::Error::RequiresVersion(want, have)) => {
            say!(
                t0,
                "v2(권한 기억) 없음: 필요 {want}, 이 시스템 {have} → v1 세션"
            );
            let (session, got) = ic
                .create_session(None, CreateSessionOptions::default().set_capabilities(caps))
                .await?;
            say!(t0, "v1 세션: 기능={got:?}");
            session
        }
        Err(e) => return Err(e.into()),
    };

    // ── 2. 화면 영역과 오른쪽 끝 경계 ──
    let zones = ic.zones(&session, Default::default()).await?.response()?;
    for r in zones.regions() {
        say!(
            t0,
            "화면 영역: {}x{} @ ({}, {})",
            r.width(),
            r.height(),
            r.x_offset(),
            r.y_offset()
        );
    }
    let right = zones
        .regions()
        .iter()
        .max_by_key(|r| r.x_offset() + r.width() as i32)
        .ok_or_else(|| anyhow!("화면 영역이 없음"))?;
    let edge = right.x_offset() + right.width() as i32;
    let (y1, y2) = (
        right.y_offset(),
        right.y_offset() + right.height() as i32 - 1,
    );
    let id = BarrierID::new(1).expect("non-zero");
    // 구현마다 경계를 픽셀 사이(edge)로 받는지 마지막 픽셀(edge-1)로 받는지 달라서 둘 다 해봄
    let mut barrier_x = None;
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
            barrier_x = Some(x);
            break;
        }
        say!(t0, "x={x} 경계는 거부됨");
    }
    let barrier_x = barrier_x.ok_or_else(|| anyhow!("오른쪽 끝 경계를 못 세움"))?;
    say!(t0, "오른쪽 끝 경계 설치: x={barrier_x}, y={y1}..{y2}");

    // ── 3. 가로챈 입력이 들어올 통로(libei) ──
    let fd = ic.connect_to_eis(&session, Default::default()).await?;
    let ctx = ei::Context::new(UnixStream::from(fd))?;
    let (_conn, mut ei_events) = ctx
        .handshake_tokio("tabula-capture-probe", ei::handshake::ContextType::Receiver)
        .await
        .map_err(|e| anyhow!("libei 핸드셰이크 실패: {e:?}"))?;
    say!(t0, "libei 연결됨");

    // ── 4. 켜기 (신호 구독을 먼저 해야 안 놓침) ──
    let mut activated = ic.receive_activated().await?;
    let mut deactivated = ic.receive_deactivated().await?;
    let mut disabled = ic.receive_disabled().await?;
    ic.enable(&session, Default::default()).await?;
    say!(
        t0,
        "준비 끝: 커서를 화면 오른쪽 끝으로 밀어보세요 (복귀: Esc / 왼쪽으로 더 밀기 / 10초)"
    );

    let deadline = tokio::time::sleep(RUN_MAX);
    tokio::pin!(deadline);
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    let mut active: Option<Active> = None;
    let mut rounds = 0u32;

    // 노트북으로 돌려주고, 커서를 경계에서 조금 떨어뜨린 뒤 다시 켬
    macro_rules! give_back {
        ($a:expr, $why:expr) => {{
            let a: &Active = $a;
            let pos = ((barrier_x - 60) as f64, a.cursor.1 as f64);
            say!(
                t0,
                "복귀({}): 가로챈 시간 {:.2}초, 이동 {}번 (합 dx={:.0}, dy={:.0}) → 커서 {:?}",
                $why,
                a.since.elapsed().as_secs_f64(),
                a.motions,
                a.sum_dx,
                a.sum_dy,
                pos
            );
            ic.release(
                &session,
                ReleaseOptions::default()
                    .set_activation_id(a.id)
                    .set_cursor_position(pos),
            )
            .await?;
            tokio::time::sleep(Duration::from_millis(500)).await;
            ic.enable(&session, Default::default()).await?;
        }};
    }

    loop {
        tokio::select! {
            _ = &mut deadline => {
                say!(t0, "3분 끝, 정리함");
                break;
            }
            Some(a) = activated.next() => {
                rounds += 1;
                let cursor = a.cursor_position().unwrap_or((0.0, 0.0));
                say!(t0, "#{rounds} 가로챔! id={:?} 커서={cursor:?} 경계={:?}", a.activation_id(), a.barrier_id());
                active = Some(Active {
                    id: a.activation_id(),
                    since: Instant::now(),
                    cursor,
                    x_hat: 0.0,
                    push: 0.0,
                    motions: 0,
                    sum_dx: 0.0,
                    sum_dy: 0.0,
                });
            }
            Some(d) = deactivated.next() => {
                say!(t0, "포털: 가로채기 끝남 (id={:?})", d.activation_id());
                active = None;
            }
            Some(_) = disabled.next() => {
                say!(t0, "포털이 세션을 껐음(Disabled) → 다시 켬");
                ic.enable(&session, Default::default()).await?;
            }
            ev = ei_events.next() => {
                let ev = match ev {
                    None => { say!(t0, "libei 연결 끊김"); break; }
                    Some(Err(e)) => { say!(t0, "libei 오류: {e:?}"); break; }
                    Some(Ok(ev)) => ev,
                };
                match ev {
                    EiEvent::SeatAdded(s) => {
                        say!(t0, "입력 좌석 추가: {:?}", s.seat.name());
                        s.seat.bind_capabilities(
                            DeviceCapability::Pointer
                                | DeviceCapability::PointerAbsolute
                                | DeviceCapability::Keyboard
                                | DeviceCapability::Scroll
                                | DeviceCapability::Button,
                        );
                        let _ = ctx.flush();
                    }
                    EiEvent::DeviceAdded(d) => {
                        say!(t0, "장치 추가: {:?} ({:?})", d.device.name(), d.device.device_type());
                    }
                    EiEvent::DeviceStartEmulating(_) => say!(t0, "입력 흐름 시작"),
                    EiEvent::DeviceStopEmulating(_) => say!(t0, "입력 흐름 멈춤"),
                    EiEvent::PointerMotion(m) => {
                        if let Some(a) = active.as_mut() {
                            a.motions += 1;
                            a.sum_dx += m.dx;
                            a.sum_dy += m.dy;
                            // 데드레코닝: x̂ = clip(x̂ + dx), 벽에 붙어 왼쪽으로 민 양을 셈
                            let next = a.x_hat + m.dx;
                            if next < 0.0 {
                                // 0을 넘어 왼쪽으로 간 만큼이 벽을 민 양
                                a.push += -next;
                                a.x_hat = 0.0;
                            } else {
                                if m.dx > 0.0 {
                                    a.push = 0.0;
                                }
                                a.x_hat = next.min(W);
                            }
                            if a.push >= P {
                                let a = active.take().expect("active");
                                give_back!(&a, "왼쪽 벽을 더 밀어서");
                            }
                        }
                    }
                    EiEvent::Button(b) => say!(t0, "버튼 {:#x} {:?}", b.button, b.state),
                    EiEvent::ScrollDelta(s) => say!(t0, "스크롤 dx={:.1} dy={:.1}", s.dx, s.dy),
                    EiEvent::ScrollDiscrete(s) => say!(t0, "스크롤(칸) {} {}", s.discrete_dx, s.discrete_dy),
                    EiEvent::KeyboardModifiers(m) => say!(t0, "수정키 {:?}", m),
                    EiEvent::KeyboardKey(k) => {
                        say!(t0, "키 {} {:?}", k.key, k.state);
                        if k.key == KEY_ESC && k.state == ei::keyboard::KeyState::Press {
                            if let Some(a) = active.take() {
                                give_back!(&a, "Esc");
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ = tick.tick() => {
                if let Some(a) = active.as_ref() {
                    if a.motions > 0 {
                        say!(t0, "  … 이동 {}번, 합 dx={:.0} dy={:.0}, 추정 x̂={:.0}/{W}, 벽 밀기 {:.0}/{P}",
                             a.motions, a.sum_dx, a.sum_dy, a.x_hat, a.push);
                    }
                    if a.since.elapsed() >= HOLD_MAX {
                        let a = active.take().expect("active");
                        give_back!(&a, "10초 안전장치");
                    }
                }
            }
        }
    }

    if let Some(a) = active.take() {
        give_back!(&a, "종료");
    }
    let _ = ic.disable(&session, Default::default()).await;
    let _ = session.close().await;
    say!(t0, "끝 (가로챈 횟수 {rounds})");
    Ok(())
}
