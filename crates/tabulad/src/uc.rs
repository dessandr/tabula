//! UC 컨트롤러 (설계 문서 "UC 상세"): 모드가 UC이고 태블릿이 입력을 받을 준비가 되면
//! 노트북 화면 오른쪽 끝 가로채기를 켜고, 가로챈 입력을 [`tabula_uc::Uc`]로 바꿔 태블릿에 보냄.
//!
//! 준비 순서 (하나라도 안 되면 경계를 켜지 않음 — 커서가 넘어갔는데 아무 일도 없으면 안 되니까):
//! 1. 태블릿이 Shizuku로 주입기를 직접 띄웠으면(`Status { privilege: Shizuku }`) 2로.
//!    아니면 adb로 태블릿 안에 주입기를 띄우고([`crate::adb`]) `UseInjector`로 알림
//! 2. 태블릿이 `Status { privilege: Shizuku | HostAdb }`로 준비 완료를 알림
//! 3. 가로채기 세션을 엶 (처음 한 번 그놈 허용 창) → 경계를 켬
//!
//! M1은 태블릿 하나만 다룸 (가장 최근에 붙은 것).

use std::time::{Duration, Instant};

use tabula_capture::{Capture, CaptureEvent};
use tabula_net::server::{Server, ServerEvent};
use tabula_proto::{InputMsg, Mode, PrivilegeMethod, ServerMsg};
use tabula_uc::{Action, Config, Uc};
use tokio::process::Command;
use tokio::sync::{mpsc, watch};
use tracing::{info, warn};

use crate::adb;

/// adb로 주입기 띄우기가 실패하면 이만큼 지나서 다시 해봄
const INJECTOR_RETRY: Duration = Duration::from_secs(10);

struct Tablet {
    id: String,
    name: String,
    /// 태블릿이 알려준 입력 주입기 상태. 처음 상태 보고 전엔 `None`
    privilege: Option<PrivilegeMethod>,
}

impl Tablet {
    /// 주입기(Shizuku든 노트북 adb든)에 붙어서 입력을 받을 수 있음
    fn ready(&self) -> bool {
        self.privilege.is_some_and(|p| p != PrivilegeMethod::None)
    }
}

struct Ctl {
    server: Server,
    uc: Uc,
    tablet: Option<Tablet>,
    injector: Option<adb::Injector>,
    injector_failed_at: Option<Instant>,
    capture: Option<Capture>,
    /// 허용 창에서 거부했거나 포털이 없음. 모드를 다시 켜면 다시 해봄
    capture_failed: bool,
    enabled: bool,
    /// 가로채는 중이면 들어온 순간의 커서 높이 (돌려줄 때 씀)
    active: Option<f32>,
}

pub fn spawn(
    server: Server,
    mode: watch::Receiver<Mode>,
    events: mpsc::UnboundedReceiver<ServerEvent>,
) {
    tokio::spawn(run(server, mode, events));
}

async fn run(
    server: Server,
    mut mode: watch::Receiver<Mode>,
    mut events: mpsc::UnboundedReceiver<ServerEvent>,
) {
    let cfg = Config {
        ralt_is_hangul: ralt_is_hangul().await,
        ..Config::default()
    };
    info!(
        ralt_is_hangul = cfg.ralt_is_hangul,
        push_to_return = cfg.push_to_return,
        "UC config"
    );
    let mut ctl = Ctl {
        server,
        uc: Uc::new(cfg),
        tablet: None,
        injector: None,
        injector_failed_at: None,
        capture: None,
        capture_failed: false,
        enabled: false,
        active: None,
    };
    let mut capture_rx: Option<mpsc::UnboundedReceiver<CaptureEvent>> = None;
    // 주입기 재시도 같은 걸 위해 가끔 다시 맞춤
    let mut tick = tokio::time::interval(Duration::from_secs(5));

    loop {
        tokio::select! {
            r = mode.changed() => {
                if r.is_err() {
                    break;
                }
                ctl.capture_failed = false;
            }
            Some(ev) = events.recv() => ctl.on_server_event(ev),
            ce = recv_opt(&mut capture_rx) => match ce {
                Some(ce) => ctl.on_capture(ce),
                None => {
                    warn!("input capture session ended");
                    capture_rx = None;
                    ctl.capture = None;
                    ctl.enabled = false;
                    ctl.active = None;
                }
            },
            status = wait_injector(&mut ctl.injector) => {
                warn!(?status, "injector exited (adb unplugged?)");
                ctl.injector = None;
                ctl.injector_failed_at = Some(Instant::now());
            }
            _ = tick.tick() => {}
        }
        let m = *mode.borrow();
        ctl.reconcile(m, &mut capture_rx).await;
    }
}

impl Ctl {
    fn on_server_event(&mut self, ev: ServerEvent) {
        match ev {
            ServerEvent::Connected(info) => {
                self.uc.set_tablet_width(info.screen.width_px as f32);
                if let Some(inj) = &self.injector {
                    self.server.send(
                        &info.id,
                        ServerMsg::UseInjector {
                            port: inj.port,
                            token: inj.token.clone(),
                        },
                    );
                }
                self.tablet = Some(Tablet {
                    id: info.id,
                    name: info.name,
                    privilege: None,
                });
            }
            ServerEvent::Disconnected { id, .. } => {
                // 같은 기기가 다시 붙으면서 옛 연결이 늦게 끊긴 거면 무시
                let still = self.server.connected().iter().any(|d| d.id == id);
                if !still && self.tablet.as_ref().is_some_and(|t| t.id == id) {
                    if self.active.is_some() {
                        self.give_back("tablet disconnected");
                    }
                    self.tablet = None;
                }
            }
            ServerEvent::Status { id, privilege, .. } => {
                if let Some(t) = self.tablet.as_mut().filter(|t| t.id == id) {
                    if t.privilege != Some(privilege) {
                        info!(tablet = %t.name, ?privilege, "tablet input injector");
                    }
                    t.privilege = Some(privilege);
                    if !t.ready() && self.active.is_some() {
                        self.give_back("tablet lost its injector");
                    }
                }
            }
            ServerEvent::ScreenChanged { id, screen }
                if self.tablet.as_ref().is_some_and(|t| t.id == id) =>
            {
                self.uc.set_tablet_width(screen.width_px as f32);
            }
            _ => {}
        }
    }

    fn on_capture(&mut self, ev: CaptureEvent) {
        match ev {
            CaptureEvent::Activated { cursor } => {
                if !self.tablet.as_ref().is_some_and(Tablet::ready) {
                    // 경계를 끄기 직전에 닿은 경우 등: 바로 돌려줌
                    if let Some(c) = &self.capture {
                        c.release(cursor.1);
                    }
                    return;
                }
                self.active = Some(cursor.1);
                for m in self.uc.enter() {
                    self.send_input(m);
                }
                info!("→ tablet");
            }
            CaptureEvent::Input(input) => {
                if self.active.is_none() {
                    return;
                }
                for a in self.uc.handle(input) {
                    match a {
                        Action::Send(m) => self.send_input(m),
                        Action::Return(why) => {
                            self.give_back(&format!("{why:?}"));
                            break;
                        }
                    }
                }
            }
            CaptureEvent::Deactivated => {
                if self.active.take().is_some() {
                    for m in self.uc.leave() {
                        self.send_input(m);
                    }
                    info!("← laptop (ended by the portal)");
                }
            }
        }
    }

    /// 태블릿에 눌린 걸 다 떼고 노트북으로 돌려줌
    fn give_back(&mut self, why: &str) {
        for m in self.uc.leave() {
            self.send_input(m);
        }
        if let (Some(y), Some(c)) = (self.active.take(), &self.capture) {
            c.release(y);
        }
        info!(%why, "← laptop");
    }

    fn send_input(&self, m: InputMsg) {
        if let Some(t) = &self.tablet {
            self.server.send_input(&t.id, m);
        }
    }

    fn set_enabled(&mut self, on: bool) {
        if on == self.enabled {
            return;
        }
        if let Some(c) = &self.capture {
            if on {
                c.enable();
                info!("UC ready: push the cursor past the right edge of the screen");
            } else {
                c.disable();
            }
            self.enabled = on;
        }
    }

    async fn reconcile(
        &mut self,
        mode: Mode,
        capture_rx: &mut Option<mpsc::UnboundedReceiver<CaptureEvent>>,
    ) {
        let Some(tablet_id) = self
            .tablet
            .as_ref()
            .filter(|_| mode == Mode::UniversalControl)
            .map(|t| t.id.clone())
        else {
            if self.active.is_some() {
                self.give_back("UC turned off");
            }
            self.set_enabled(false);
            if self.injector.take().is_some() {
                info!("injector stopped");
            }
            return;
        };

        // 1. 주입기. 태블릿이 Shizuku로 직접 띄웠으면 노트북 adb 쪽은 필요 없음.
        //    처음 상태 보고 전엔 기다림 (Shizuku인데 괜히 adb로 하나 더 띄우지 않게)
        let privilege = self.tablet.as_ref().and_then(|t| t.privilege);
        if privilege == Some(PrivilegeMethod::Shizuku) && self.injector.take().is_some() {
            info!("tablet uses Shizuku; laptop adb injector stopped");
        }
        let retry_ok = self
            .injector_failed_at
            .map_or(true, |t| t.elapsed() >= INJECTOR_RETRY);
        if self.injector.is_none() && privilege == Some(PrivilegeMethod::None) && retry_ok {
            match adb::launch().await {
                Ok(inj) => {
                    info!(serial = %inj.serial, port = inj.port, "injector started on the tablet");
                    self.server.send(
                        &tablet_id,
                        ServerMsg::UseInjector {
                            port: inj.port,
                            token: inj.token.clone(),
                        },
                    );
                    self.injector = Some(inj);
                    self.injector_failed_at = None;
                }
                Err(e) => {
                    warn!("could not start the injector: {e:#}");
                    self.injector_failed_at = Some(Instant::now());
                }
            }
        }

        // 2–3. 태블릿이 준비되면 가로채기
        let ready = self.tablet.as_ref().is_some_and(Tablet::ready);
        if ready && self.capture.is_none() && !self.capture_failed {
            match Capture::open().await {
                Ok((c, rx)) => {
                    self.capture = Some(c);
                    *capture_rx = Some(rx);
                    self.enabled = false;
                }
                Err(e) => {
                    warn!("input capture unavailable: {e:#}");
                    self.capture_failed = true;
                }
            }
        }
        if !ready && self.active.is_some() {
            self.give_back("tablet not ready");
        }
        self.set_enabled(ready);
    }
}

async fn recv_opt<T>(rx: &mut Option<mpsc::UnboundedReceiver<T>>) -> Option<T> {
    match rx {
        Some(r) => r.recv().await,
        None => std::future::pending().await,
    }
}

async fn wait_injector(
    inj: &mut Option<adb::Injector>,
) -> std::io::Result<std::process::ExitStatus> {
    match inj {
        Some(i) => i.exited().await,
        None => std::future::pending().await,
    }
}

/// 우분투 `kr104` 배치(또는 `korean:ralt_hangul`)면 오른쪽 Alt가 한/영 키
async fn ralt_is_hangul() -> bool {
    async fn get(key: &str) -> String {
        Command::new("gsettings")
            .args(["get", "org.gnome.desktop.input-sources", key])
            .output()
            .await
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    }
    get("sources").await.contains("kr104")
        || get("xkb-options").await.contains("korean:ralt_hangul")
}
