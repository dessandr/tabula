//! 태블릿 쪽 Rust 코어. 안드 앱(Kotlin)이 uniffi로 부름.
//!
//! Kotlin은 화면·배터리 같은 기기 정보만 넘기고, 신원·페어링 저장, mDNS로 노트북 찾기,
//! 연결 유지와 재접속은 여기서 함. 상태가 바뀌면 [`CoreListener`]로 알려줌.
//!
//! ```text
//! Kotlin                               TabulaCore
//!   TabulaCore(dir, name, ...)    ──▶  신원 로드/생성, 저장된 노트북 읽기
//!   pair(uri) / start()           ──▶  연결 루프 시작 (끊기면 알아서 재접속)
//!   setScreen() / setBattery()    ──▶  연결돼 있으면 노트북에 바로 보냄
//!                                 ◀──  listener.onState / onMode / onRtt (Rust 스레드에서 불림)
//! ```

uniffi::setup_scaffolding!();

mod injector;
mod link;
mod merge;
mod store;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tabula_net::{Fingerprint, Identity, PairingOffer};
use tabula_proto::{Mode, ScreenInfo};
use tokio::sync::{watch, Notify};
use tracing::{debug, info};

use crate::link::{DeviceState, LocalInjector, LoopFlags, Target};
use crate::store::Store;

/// 실제 앱에서 mDNS로 노트북을 찾는 시간. 못 찾으면 저장된 주소로 시도함.
const MDNS_TIMEOUT: Duration = Duration::from_millis(1500);

// ───────────────────────────── FFI 타입 ─────────────────────────────

/// 태블릿 화면. 노트북이 사이드카 가상 모니터 크기와 UC 커서 계산에 씀.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct Screen {
    pub width_px: u32,
    pub height_px: u32,
    pub density_dpi: u32,
    /// 0, 90, 180, 270
    pub rotation_deg: u16,
}

impl From<Screen> for ScreenInfo {
    fn from(s: Screen) -> Self {
        ScreenInfo {
            width_px: s.width_px,
            height_px: s.height_px,
            density_dpi: s.density_dpi,
            rotation_deg: s.rotation_deg,
        }
    }
}

/// 노트북이 정한 모드 (GNOME 빠른 설정 토글).
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum HostMode {
    Off,
    UniversalControl,
    Sidecar,
}

impl From<Mode> for HostMode {
    fn from(m: Mode) -> Self {
        match m {
            Mode::Off => HostMode::Off,
            Mode::UniversalControl => HostMode::UniversalControl,
            Mode::Sidecar => HostMode::Sidecar,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum LinkState {
    /// 페어링된 노트북이 없음. QR을 스캔해야 함. `reason`은 페어링이 풀린 이유.
    Unpaired {
        reason: Option<String>,
    },
    /// 노트북을 찾거나 붙는 중
    Connecting {
        host_name: String,
    },
    Connected {
        host_name: String,
    },
    /// 연결이 안 됨. `in_secs`초 뒤에 다시 시도함 (`retry_now()`로 앞당길 수 있음).
    Retrying {
        host_name: String,
        reason: String,
        in_secs: u32,
    },
    /// `stop()`됨
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostInfo {
    pub name: String,
    /// 노트북 지문 앞 8자 (`tabulad status`의 "호스트 지문"과 같음)
    pub fingerprint_short: String,
}

#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum CoreError {
    #[error("tabula 페어링 QR이 아님: {0}")]
    BadQr(String),
    #[error("저장소 오류: {0}")]
    Storage(String),
}

/// Kotlin이 구현함. Rust 스레드에서 불리니까 UI에 쓰려면 메인 스레드로 넘겨야 함.
#[uniffi::export(foreign)]
pub trait CoreListener: Send + Sync {
    fn on_state(&self, state: LinkState);
    fn on_mode(&self, mode: HostMode);
    fn on_rtt(&self, millis: f64);
}

// ───────────────────────────── 코어 ─────────────────────────────

/// 연결 루프와 공유하는 것들.
pub(crate) struct Shared {
    pub identity: Identity,
    pub store: Store,
    pub device_name: String,
    pub app_version: String,
    pub device: watch::Sender<DeviceState>,
    /// `retry_now()`가 재시도 대기를 깨움
    pub nudge: Notify,
    /// 앱이 Shizuku로 띄운 주입기. 연결 루프가 지켜보다 붙음
    pub local_injector: watch::Sender<Option<LocalInjector>>,
    pub mdns_timeout: Duration,
    listener: Arc<dyn CoreListener>,
    /// 연결 루프 세대. 루프를 새로 띄우거나 멈추면 올라가고, 예전 루프의 늦은 알림은 버림.
    generation: AtomicU64,
}

impl Shared {
    fn is_current(&self, generation: u64) -> bool {
        self.generation.load(Ordering::SeqCst) == generation
    }

    pub fn emit_state(&self, generation: u64, s: LinkState) {
        if self.is_current(generation) {
            debug!(?s, "state");
            self.listener.on_state(s);
        }
    }

    pub fn emit_mode(&self, generation: u64, m: HostMode) {
        if self.is_current(generation) {
            self.listener.on_mode(m);
        }
    }

    pub fn emit_rtt(&self, generation: u64, millis: f64) {
        if self.is_current(generation) {
            self.listener.on_rtt(millis);
        }
    }
}

struct Running {
    stop: watch::Sender<bool>,
    flags: Arc<LoopFlags>,
    /// 이 루프가 붙으려는 노트북
    fp: Fingerprint,
}

impl Running {
    fn alive(&self) -> bool {
        !self.flags.done.load(Ordering::SeqCst)
    }
}

#[derive(uniffi::Object)]
pub struct TabulaCore {
    /// Drop에서 꺼내서 `shutdown_background`하려고 Option
    rt: Option<tokio::runtime::Runtime>,
    shared: Arc<Shared>,
    running: Mutex<Option<Running>>,
}

#[uniffi::export]
impl TabulaCore {
    /// `data_dir`: 앱 전용 디렉터리 (안드에선 `filesDir`). 기기 인증서와 노트북 정보를 저장함.
    #[uniffi::constructor]
    pub fn new(
        data_dir: String,
        device_name: String,
        app_version: String,
        screen: Screen,
        listener: Arc<dyn CoreListener>,
    ) -> Result<Arc<Self>, CoreError> {
        init_logging();
        Self::with_options(
            PathBuf::from(data_dir),
            device_name,
            app_version,
            screen,
            listener,
            MDNS_TIMEOUT,
        )
        .map(Arc::new)
    }

    /// 저장된(페어링된) 노트북.
    pub fn paired_host(&self) -> Option<HostInfo> {
        self.shared.store.load().map(|h| HostInfo {
            fingerprint_short: h.fp.chars().take(8).collect(),
            name: h.name,
        })
    }

    /// QR(또는 `tabula://pair?...` 딥링크)로 노트북과 페어링하고 연결을 유지함.
    /// 다른 노트북과 연결돼 있었으면 끊고 새 노트북으로 감. 저장은 페어링이 성공한 뒤에 함.
    pub fn pair(&self, uri: String) -> Result<(), CoreError> {
        let offer = PairingOffer::from_uri(&uri).map_err(|e| CoreError::BadQr(format!("{e:#}")))?;
        // 같은 노트북에 이미 붙어 있으면 그대로 둠. 같은 QR이 다시 들어와도(화면 회전으로
        // 딥링크를 또 처리하는 경우 등) 연결을 끊었다 붙이지 않게.
        if self.running.lock().unwrap().as_ref().is_some_and(|r| {
            r.alive() && r.fp == offer.fingerprint && r.flags.connected.load(Ordering::SeqCst)
        }) {
            info!(host = %offer.host_name, "already connected to this host; pair() ignored");
            return Ok(());
        }
        info!(host = %offer.host_name, fp = %offer.fingerprint.short(), "pairing");
        self.launch(Target {
            fp: offer.fingerprint,
            host_name: offer.host_name.clone(),
            addrs: offer.socket_addrs(),
            token: Some(offer.token),
        });
        Ok(())
    }

    /// 저장된 노트북과 연결을 유지함. 이미 돌고 있으면 재시도 대기만 앞당김
    /// (앱이 앞으로 나올 때마다 불러도 됨). 페어링된 노트북이 없으면 `Unpaired`를 알림.
    pub fn start(&self) {
        if self
            .running
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(Running::alive)
        {
            self.retry_now();
            return;
        }
        let Some(host) = self.shared.store.load() else {
            let generation = self.bump_generation();
            self.shared
                .emit_state(generation, LinkState::Unpaired { reason: None });
            return;
        };
        let fp = match Fingerprint::parse(&host.fp) {
            Ok(fp) => fp,
            Err(e) => {
                tracing::warn!("saved host has a bad fingerprint, forgetting it: {e:#}");
                let _ = self.shared.store.delete();
                let generation = self.bump_generation();
                self.shared
                    .emit_state(generation, LinkState::Unpaired { reason: None });
                return;
            }
        };
        self.launch(Target {
            fp,
            host_name: host.name,
            addrs: host.addrs,
            token: None,
        });
    }

    /// 연결을 끊고(노트북에 Bye) 재접속도 멈춤.
    pub fn stop(&self) {
        self.halt();
        let generation = self.bump_generation();
        self.shared.emit_state(generation, LinkState::Stopped);
    }

    /// 앱이 Shizuku로 띄운 shell 권한 주입기(127.0.0.1:port)를 알려줌. 노트북에 연결돼 있으면
    /// 바로 붙고, 아니면 다음에 연결될 때 붙음. 노트북이 adb로 띄운 주입기보다 우선함.
    pub fn use_local_injector(&self, port: u16, token: String) {
        self.shared
            .local_injector
            .send_replace(Some(LocalInjector { port, token }));
    }

    /// Shizuku 주입기가 사라짐 (Shizuku가 꺼졌거나 서비스가 죽음).
    pub fn clear_local_injector(&self) {
        self.shared.local_injector.send_replace(None);
    }

    /// 재시도 대기 중이면 바로 다시 시도함 (와이파이가 다시 붙었을 때 등).
    pub fn retry_now(&self) {
        // notify_one이면 대기 중인 루프가 없을 때(연결돼 있을 때) 허가가 남아서,
        // 나중에 끊겼을 때 첫 백오프를 건너뜀. 지금 기다리는 루프만 깨움.
        self.shared.nudge.notify_waiters();
    }

    pub fn set_screen(&self, screen: Screen) {
        self.shared.device.send_modify(|d| d.screen = screen);
    }

    pub fn set_battery(&self, pct: Option<u8>, charging: bool) {
        self.shared.device.send_modify(|d| {
            d.battery_pct = pct;
            d.charging = charging;
        });
    }

    /// 이 태블릿에서 페어링 정보를 지움. 노트북 쪽 목록은 `tabulad forget`으로 따로 지워야 함.
    pub fn forget(&self) -> Result<(), CoreError> {
        self.halt();
        self.shared
            .store
            .delete()
            .map_err(|e| CoreError::Storage(format!("{e:#}")))?;
        let generation = self.bump_generation();
        self.shared
            .emit_state(generation, LinkState::Unpaired { reason: None });
        Ok(())
    }
}

impl TabulaCore {
    pub(crate) fn with_options(
        dir: PathBuf,
        device_name: String,
        app_version: String,
        screen: Screen,
        listener: Arc<dyn CoreListener>,
        mdns_timeout: Duration,
    ) -> Result<Self, CoreError> {
        let storage = |e: anyhow::Error| CoreError::Storage(format!("{e:#}"));
        let identity = Identity::load_or_create(&dir, "device").map_err(storage)?;
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("tabula-core")
            .enable_all()
            .build()
            .map_err(|e| CoreError::Storage(format!("tokio runtime: {e}")))?;
        let (device, _) = watch::channel(DeviceState {
            screen,
            battery_pct: None,
            charging: false,
        });
        info!(fp = %identity.fingerprint.short(), "tabula core ready");
        Ok(TabulaCore {
            rt: Some(rt),
            shared: Arc::new(Shared {
                identity,
                store: Store::new(&dir),
                device_name,
                app_version,
                device,
                nudge: Notify::new(),
                local_injector: watch::channel(None).0,
                mdns_timeout,
                listener,
                generation: AtomicU64::new(0),
            }),
            running: Mutex::new(None),
        })
    }

    fn bump_generation(&self) -> u64 {
        self.shared.generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// 돌고 있는 연결 루프를 멈춤 (루프가 알아서 Bye 보내고 끝냄).
    fn halt(&self) {
        if let Some(r) = self.running.lock().unwrap().take() {
            let _ = r.stop.send(true);
        }
    }

    fn launch(&self, target: Target) {
        self.halt();
        let generation = self.bump_generation();
        // 루프가 첫 알림을 보내기 전에 호출한 쪽이 상태를 읽어도 옛 상태가 안 보이게 바로 알림
        self.shared.emit_state(
            generation,
            LinkState::Connecting {
                host_name: target.host_name.clone(),
            },
        );
        let (stop, stop_rx) = watch::channel(false);
        let rt = self.rt.as_ref().expect("runtime lives until drop");
        let flags = Arc::new(LoopFlags::default());
        let fp = target.fp;
        rt.spawn(link::run(
            self.shared.clone(),
            generation,
            target,
            stop_rx,
            flags.clone(),
        ));
        *self.running.lock().unwrap() = Some(Running { stop, flags, fp });
    }
}

impl Drop for TabulaCore {
    fn drop(&mut self) {
        self.halt();
        // mDNS 탐색(블로킹 스레드)이 끝나길 기다리지 않음
        if let Some(rt) = self.rt.take() {
            rt.shutdown_background();
        }
    }
}

fn init_logging() {
    #[cfg(target_os = "android")]
    {
        use tracing_subscriber::prelude::*;
        let _ = tracing_subscriber::registry()
            .with(
                paranoid_android::layer("tabula")
                    // logcat엔 터미널 색 코드가 그대로 찍힘
                    .with_ansi(false)
                    .with_filter(tracing_subscriber::EnvFilter::new(
                        "info,quinn=warn,mdns_sd=warn",
                    )),
            )
            .try_init();
    }
}
