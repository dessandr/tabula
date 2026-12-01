//! 연결 루프: 노트북 찾기 → 접속(첫 연결이면 페어링) → 유지 → 끊기면 백오프 후 재접속.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use tabula_net::client::{connect, ClientError, ClientOptions, Session};
use tabula_net::{mdns, now_us, Fingerprint};
use tabula_proto::{ClientMsg, DeviceKind, ErrorCode, InputMsg, PrivilegeMethod, ServerMsg};
use tokio::sync::watch;
use tracing::{debug, info, warn};

use crate::injector::Injector;
use crate::merge::MouseMerger;
use crate::store::SavedHost;
use crate::{LinkState, Screen, Shared};

/// RTT 표시용 핑 간격. 연결 유지는 QUIC keep-alive(4초)가 따로 함.
const PING_EVERY: Duration = Duration::from_secs(5);
/// UC 입력을 받은 뒤 이 시간 동안은 와이파이 절전을 막는 핑을 보냄.
///
/// 태블릿이 받기만 하면 와이파이가 절전에 들어가고, 공유기는 다음 비콘(약 100 ms)까지 패킷을
/// 모았다가 한꺼번에 넘김 → 커서가 멈췄다 튐. 태블릿이 계속 조금씩 보내면 깨어 있음.
/// 앱이 앞에 없을 때(UC 중엔 보통 다른 앱이 앞에 있음) 안드로이드 저지연 Wi-Fi 잠금은 안 먹어서 이렇게 함.
const KEEP_AWAKE_FOR: Duration = Duration::from_secs(30);
const KEEP_AWAKE_EVERY: Duration = Duration::from_millis(20);
/// 절전 방지 핑의 seq 표시 (노트북은 seq를 그대로 돌려줌). 이 핑의 RTT는 화면에 안 띄우고 통계로만 씀.
const AWAKE_SEQ: u32 = 1 << 31;
/// UC 통계를 로그로 남기는 간격 (입력이 있었을 때만)
const STATS_EVERY: Duration = Duration::from_secs(10);
/// 재시도 간격(초). 마지막 값에서 멈춤.
const BACKOFF_SECS: [u64; 6] = [1, 2, 4, 8, 15, 30];
/// host.json에 남길 주소 수
const MAX_SAVED_ADDRS: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DeviceState {
    pub screen: Screen,
    pub battery_pct: Option<u8>,
    pub charging: bool,
}

impl DeviceState {
    fn status_msg(&self, injector: &Option<Injector>) -> ClientMsg {
        ClientMsg::Status {
            battery_pct: self.battery_pct,
            charging: self.charging,
            privilege: injector.as_ref().map_or(PrivilegeMethod::None, |i| i.via),
        }
    }
}

/// 붙을 노트북.
pub(crate) struct Target {
    pub fp: Fingerprint,
    pub host_name: String,
    pub addrs: Vec<SocketAddr>,
    /// 첫 페어링이면 QR의 일회용 토큰
    pub token: Option<String>,
}

enum Ended {
    Stopped,
    /// 노트북이 페어링을 해제함 (`tabulad forget`)
    Forgotten,
    Lost(String),
}

/// 루프 밖(`TabulaCore`)에서 보는 루프 상태.
#[derive(Default)]
pub(crate) struct LoopFlags {
    /// 스스로 끝났는지 (페어링 해제 등). 마지막 상태를 알리기 *전에* 세워짐.
    pub done: AtomicBool,
    /// 지금 노트북과 연결돼 있는지
    pub connected: AtomicBool,
}

/// 연결 루프. 스스로 끝나면(페어링 해제 등) `done`을 먼저 세우고 마지막 상태를 알림.
/// 순서가 반대면, 그 알림을 받은 쪽이 바로 `start()`를 불렀을 때 아직 도는 루프로 보여서 무시됨.
pub(crate) async fn run(
    shared: Arc<Shared>,
    generation: u64,
    target: Target,
    stop: watch::Receiver<bool>,
    flags: Arc<LoopFlags>,
) {
    let last = run_inner(&shared, generation, target, stop, &flags).await;
    flags.done.store(true, Ordering::SeqCst);
    if let Some(state) = last {
        shared.emit_state(generation, state);
    }
}

/// `stop()`되면 `None`, 다시 시도할 수 없게 끝나면 마지막 상태.
async fn run_inner(
    shared: &Shared,
    generation: u64,
    mut target: Target,
    mut stop: watch::Receiver<bool>,
    flags: &LoopFlags,
) -> Option<LinkState> {
    let mut attempt = 0usize;
    // 주입기 연결은 노트북과 재접속해도 유지함 (주입기는 태블릿 안에 있음)
    let mut injector: Option<Injector> = None;
    let mut local = shared.local_injector.subscribe();
    // 첫 Connecting은 launch()가 동기로 알림 (pair() 직후 상태를 바로 믿을 수 있게)
    loop {
        let addrs = tokio::select! {
            a = discover(shared, &target) => a,
            _ = stopped(&mut stop) => return None,
        };
        let hello_screen = shared.device.borrow().screen;
        let opts = ClientOptions {
            device_name: shared.device_name.clone(),
            kind: DeviceKind::Tablet,
            screen: hello_screen.into(),
            app_version: shared.app_version.clone(),
        };
        debug!(?addrs, pairing = target.token.is_some(), "connecting");
        let result = tokio::select! {
            r = connect(&shared.identity, target.fp, &addrs, target.token.as_deref(), &opts) => r,
            _ = stopped(&mut stop) => return None,
        };

        let reason = match result {
            Ok(session) => {
                let host = SavedHost {
                    fp: target.fp.to_string(),
                    name: session.host_name.clone(),
                    addrs: merge_addrs(&[session.conn.remote_address()], &addrs),
                };
                if let Err(e) = shared.store.save(&host) {
                    warn!("could not save host: {e:#}");
                }
                if session.newly_paired {
                    info!(host = %host.name, "paired");
                }
                target.host_name = host.name;
                target.addrs = host.addrs;
                target.token = None;
                attempt = 0;
                flags.connected.store(true, Ordering::SeqCst);
                shared.emit_state(
                    generation,
                    LinkState::Connected {
                        host_name: target.host_name.clone(),
                    },
                );
                let ended = drive(
                    shared,
                    generation,
                    session,
                    hello_screen,
                    &mut stop,
                    &mut injector,
                    &mut local,
                )
                .await;
                flags.connected.store(false, Ordering::SeqCst);
                match ended {
                    Ended::Stopped => return None,
                    Ended::Forgotten => {
                        let _ = shared.store.delete();
                        return Some(LinkState::Unpaired {
                            reason: Some("노트북에서 페어링을 해제했어요".into()),
                        });
                    }
                    Ended::Lost(r) => r,
                }
            }
            Err(ClientError::NotPaired) => {
                let _ = shared.store.delete();
                return Some(LinkState::Unpaired {
                    reason: Some(
                        "노트북에 이 태블릿의 페어링 정보가 없어요. QR을 다시 스캔해 주세요".into(),
                    ),
                });
            }
            Err(ClientError::PairingRejected) => {
                return Some(LinkState::Unpaired {
                        reason: Some("QR이 만료됐거나 이미 쓰였어요. 노트북에서 `tabulad pair`로 새 QR을 띄워 주세요".into()),
                    });
            }
            Err(ClientError::Unreachable) => {
                "노트북을 찾을 수 없어요 (같은 와이파이인지, tabulad가 켜져 있는지 확인)".into()
            }
            Err(ClientError::Version(m)) => format!("노트북과 버전이 안 맞아요: {m}"),
            Err(e) => format!("{e:#}"),
        };

        let wait = Duration::from_secs(BACKOFF_SECS[attempt.min(BACKOFF_SECS.len() - 1)]);
        attempt += 1;
        info!(%reason, retry_in = wait.as_secs(), "link down");
        shared.emit_state(
            generation,
            LinkState::Retrying {
                host_name: target.host_name.clone(),
                reason,
                in_secs: wait.as_secs() as u32,
            },
        );
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = shared.nudge.notified() => {}
            _ = stopped(&mut stop) => return None,
        }
        shared.emit_state(
            generation,
            LinkState::Connecting {
                host_name: target.host_name.clone(),
            },
        );
    }
}

/// 연결된 동안: 핑, 노트북 메시지 처리, 기기 상태 변화 전달.
async fn drive(
    shared: &Shared,
    generation: u64,
    mut s: Session,
    hello_screen: Screen,
    stop: &mut watch::Receiver<bool>,
    injector: &mut Option<Injector>,
    local: &mut watch::Receiver<Option<LocalInjector>>,
) -> Ended {
    let lost = || Ended::Lost("연결이 끊겼어요".into());
    let mut device = shared.device.subscribe();
    let mut sent = *device.borrow_and_update();
    let mut input = s.take_input().expect("fresh session has an input receiver");
    let mut dropped_inputs = 0u64;
    // 앱이 Shizuku 주입기를 알려줬으면 (연결 전에 왔어도) 지금 맞춤
    let want = local.borrow_and_update().clone();
    apply_local(injector, want).await;
    if s.send(sent.status_msg(injector)).is_err() {
        return lost();
    }
    // 접속하는 사이 화면이 돌아갔을 수 있음
    if sent.screen != hello_screen
        && s.send(ClientMsg::ScreenChanged(sent.screen.into()))
            .is_err()
    {
        return lost();
    }

    let mut tick = tokio::time::interval(PING_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut seq = 0u32;
    let mut merger = MouseMerger::default();
    let mut awake = tokio::time::interval(KEEP_AWAKE_EVERY);
    awake.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut awake_seq = 0u32;
    let mut last_input: Option<Instant> = None;
    let mut awake_rtts: Vec<f64> = Vec::new();
    let mut stats_tick = tokio::time::interval(STATS_EVERY);
    stats_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        let flush_at = merger.deadline();
        let keep_awake = last_input.is_some_and(|t| t.elapsed() < KEEP_AWAKE_FOR);
        tokio::select! {
            _ = tick.tick() => {
                seq = seq.wrapping_add(1) & !AWAKE_SEQ;
                if s.send(ClientMsg::Ping { seq, sent_us: now_us() }).is_err() {
                    return lost();
                }
            }
            _ = awake.tick(), if keep_awake => {
                awake_seq = awake_seq.wrapping_add(1) | AWAKE_SEQ;
                if s.send(ClientMsg::Ping { seq: awake_seq, sent_us: now_us() }).is_err() {
                    return lost();
                }
            }
            _ = tokio::time::sleep_until(flush_at.unwrap_or_else(Instant::now).into()),
                if flush_at.is_some() =>
            {
                if let Some(m) = merger.flush() {
                    if inject(injector, &m, &mut dropped_inputs).await
                        && s.send(sent.status_msg(injector)).is_err()
                    {
                        return lost();
                    }
                }
            }
            _ = stats_tick.tick() => {
                let st = merger.take_stats();
                if st.msgs > 0 {
                    let (p50, p95, max) = percentiles(&mut awake_rtts);
                    info!(
                        mouse_msgs = st.msgs,
                        reports = st.reports,
                        max_merged = st.max_merged,
                        bursts = st.bursts,
                        awake_pings = awake_rtts.len(),
                        rtt_p50_ms = p50,
                        rtt_p95_ms = p95,
                        rtt_max_ms = max,
                        "uc stats (last {}s)", STATS_EVERY.as_secs()
                    );
                }
                awake_rtts.clear();
            }
            msg = s.recv() => match msg {
                Some(ServerMsg::Pong { seq, sent_us }) => {
                    let ms = now_us().saturating_sub(sent_us) as f64 / 1000.0;
                    if seq & AWAKE_SEQ != 0 {
                        awake_rtts.push(ms);
                    } else {
                        shared.emit_rtt(generation, ms);
                    }
                }
                Some(ServerMsg::SetMode(m)) => shared.emit_mode(generation, m.into()),
                Some(ServerMsg::UseInjector { port, token }) => {
                    if injector.as_ref().is_some_and(|i| {
                        (i.port == port && i.token == token) || i.via == PrivilegeMethod::Shizuku
                    }) {
                        // 이미 그 주입기거나, Shizuku 주입기가 있으면 노트북 adb 쪽은 안 씀
                        continue;
                    }
                    *injector = match Injector::connect(port, &token, PrivilegeMethod::HostAdb).await {
                        Ok(i) => {
                            info!(port, "injector connected: virtual mouse and keyboard ready");
                            Some(i)
                        }
                        Err(e) => {
                            warn!("injector: {e:#}");
                            None
                        }
                    };
                    if s.send(sent.status_msg(injector)).is_err() {
                        return lost();
                    }
                }
                Some(ServerMsg::Error { code: ErrorCode::NotPaired, .. }) => return Ended::Forgotten,
                Some(ServerMsg::Error { message, .. }) => return Ended::Lost(message),
                Some(other) => debug!(?other, "ignored message"),
                None => return lost(),
            },
            changed = local.changed() => {
                if changed.is_err() {
                    continue;
                }
                let want = local.borrow_and_update().clone();
                apply_local(injector, want).await;
                if s.send(sent.status_msg(injector)).is_err() {
                    return lost();
                }
            }
            Some(m) = input.recv() => {
                let now = Instant::now();
                last_input = Some(now);
                for m in merger.push(m, now) {
                    if inject(injector, &m, &mut dropped_inputs).await
                        && s.send(sent.status_msg(injector)).is_err()
                    {
                        return lost();
                    }
                }
            }
            changed = device.changed() => {
                if changed.is_err() {
                    // Sender는 Shared에 있어서 코어가 살아 있는 동안 안 닫힘
                    continue;
                }
                let now = *device.borrow_and_update();
                if now.screen != sent.screen
                    && s.send(ClientMsg::ScreenChanged(now.screen.into())).is_err()
                {
                    return lost();
                }
                if (now.battery_pct, now.charging) != (sent.battery_pct, sent.charging)
                    && s.send(now.status_msg(injector)).is_err()
                {
                    return lost();
                }
                sent = now;
            }
            _ = stopped(stop) => {
                s.close().await;
                return Ended::Stopped;
            }
        }
    }
}

/// 주입기에 넣음. 주입기를 잃었으면 true (노트북에 상태를 다시 보내야 함).
async fn inject(injector: &mut Option<Injector>, m: &InputMsg, dropped: &mut u64) -> bool {
    match injector.as_mut() {
        Some(inj) => {
            if let Err(e) = inj.send(m).await {
                warn!("injector lost: {e:#}");
                *injector = None;
                return true;
            }
        }
        None => {
            *dropped += 1;
            if *dropped == 1 || *dropped % 1000 == 0 {
                warn!(
                    dropped_inputs = *dropped,
                    "UC input but no injector; dropping"
                );
            }
        }
    }
    false
}

/// (p50, p95, 최대) ms. 비었으면 0.
fn percentiles(v: &mut [f64]) -> (f64, f64, f64) {
    if v.is_empty() {
        return (0.0, 0.0, 0.0);
    }
    v.sort_by(|a, b| a.total_cmp(b));
    let at = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    (at(0.5), at(0.95), v[v.len() - 1])
}

/// mDNS로 찾은 주소를 앞에, 알던 주소를 뒤에.
async fn discover(shared: &Shared, t: &Target) -> Vec<SocketAddr> {
    let timeout = shared.mdns_timeout;
    if timeout.is_zero() {
        return t.addrs.clone();
    }
    let fp = t.fp;
    let found = tokio::task::spawn_blocking(move || mdns::find_host(&fp, timeout))
        .await
        .ok()
        .and_then(|r| r.map_err(|e| debug!("mDNS: {e:#}")).ok())
        .unwrap_or_default();
    merge_addrs(&found, &t.addrs)
}

fn merge_addrs(first: &[SocketAddr], rest: &[SocketAddr]) -> Vec<SocketAddr> {
    let mut out: Vec<SocketAddr> = Vec::new();
    for a in first.iter().chain(rest) {
        if !out.contains(a) {
            out.push(*a);
        }
    }
    out.truncate(MAX_SAVED_ADDRS);
    out
}

/// `stop()`될 때까지 기다림 (코어가 사라져도 끝남).
async fn stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|s| *s).await;
}

#[cfg(test)]
mod unit {
    use super::*;

    #[test]
    fn merge_keeps_order_and_dedups() {
        let a: SocketAddr = "10.0.0.1:1".parse().unwrap();
        let b: SocketAddr = "10.0.0.2:1".parse().unwrap();
        let c: SocketAddr = "10.0.0.3:1".parse().unwrap();
        assert_eq!(merge_addrs(&[b], &[a, b, c]), vec![b, a, c]);
        let many: Vec<SocketAddr> = (0..20)
            .map(|i| format!("10.0.0.{i}:1").parse().unwrap())
            .collect();
        assert_eq!(merge_addrs(&[], &many).len(), MAX_SAVED_ADDRS);
    }
}

/// 앱이 Shizuku로 띄운 주입기 (127.0.0.1:port, 토큰).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LocalInjector {
    pub port: u16,
    pub token: String,
}

/// Shizuku 주입기를 원하는 상태로 맞춤. 붙기에 실패하면 지금 쓰던 걸 그대로 둠.
async fn apply_local(injector: &mut Option<Injector>, want: Option<LocalInjector>) {
    match want {
        Some(l) => {
            if injector
                .as_ref()
                .is_some_and(|i| i.port == l.port && i.token == l.token)
            {
                return;
            }
            match Injector::connect(l.port, &l.token, PrivilegeMethod::Shizuku).await {
                Ok(i) => {
                    info!(port = l.port, "Shizuku injector connected");
                    *injector = Some(i);
                }
                Err(e) => warn!("Shizuku injector: {e:#}"),
            }
        }
        None => {
            if injector
                .as_ref()
                .is_some_and(|i| i.via == PrivilegeMethod::Shizuku)
            {
                info!("Shizuku injector released");
                *injector = None;
            }
        }
    }
}
