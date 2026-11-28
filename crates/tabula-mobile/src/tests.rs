//! 실제 tabula-net 서버를 같은 프로세스에 띄우고 코어를 붙여보는 테스트.
//! 코어는 자기 tokio 런타임을 가지니까 테스트는 동기 함수로 쓰고, 서버는 별도 런타임에서 돌림.

use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tabula_net::server::{Server, ServerEvent, ServerOptions};
use tabula_net::{Identity, PairedStore, PairingOffer};
use tabula_proto::Mode;

use super::*;

const WAIT: Duration = Duration::from_secs(10);

#[derive(Debug)]
enum Ev {
    State(LinkState),
    Mode(HostMode),
    Rtt,
}

struct Rec(Mutex<mpsc::Sender<Ev>>);

impl CoreListener for Rec {
    fn on_state(&self, state: LinkState) {
        let _ = self.0.lock().unwrap().send(Ev::State(state));
    }
    fn on_mode(&self, mode: HostMode) {
        let _ = self.0.lock().unwrap().send(Ev::Mode(mode));
    }
    fn on_rtt(&self, _millis: f64) {
        let _ = self.0.lock().unwrap().send(Ev::Rtt);
    }
}

struct Laptop {
    rt: tokio::runtime::Runtime,
    server: Server,
    events: tokio::sync::mpsc::UnboundedReceiver<ServerEvent>,
    host: Identity,
    _dir: tempfile::TempDir,
}

impl Laptop {
    fn start() -> Laptop {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let host = Identity::load_or_create(dir.path(), "host").unwrap();
        let store = PairedStore::load(&dir.path().join("paired.json")).unwrap();
        let (server, events) = {
            let _g = rt.enter();
            Server::bind(
                &host,
                store,
                ServerOptions {
                    bind: "127.0.0.1:0".parse().unwrap(),
                    host_name: "laptop".into(),
                },
            )
            .unwrap()
        };
        let srv = server.clone();
        rt.spawn(async move { srv.run().await });
        Laptop {
            rt,
            server,
            events,
            host,
            _dir: dir,
        }
    }

    fn pairing_uri(&self) -> String {
        PairingOffer {
            hosts: vec!["127.0.0.1".parse().unwrap()],
            port: self.server.local_addr().unwrap().port(),
            fingerprint: self.host.fingerprint,
            token: self.server.start_pairing(Duration::from_secs(60)),
            host_name: "laptop".into(),
        }
        .to_uri()
    }

    /// 조건에 맞는 서버 이벤트가 올 때까지 (나머지는 버림)
    fn wait_event(&mut self, mut want: impl FnMut(&ServerEvent) -> bool) -> ServerEvent {
        let events = &mut self.events;
        self.rt.block_on(async {
            tokio::time::timeout(WAIT, async {
                loop {
                    let ev = events.recv().await.expect("server events closed");
                    if want(&ev) {
                        return ev;
                    }
                }
            })
            .await
            .expect("server event timeout")
        })
    }
}

struct Tablet {
    core: TabulaCore,
    rx: mpsc::Receiver<Ev>,
    dir: tempfile::TempDir,
}

const SCREEN: Screen = Screen {
    width_px: 2560,
    height_px: 1600,
    density_dpi: 320,
    rotation_deg: 0,
};

impl Tablet {
    fn new() -> Tablet {
        Self::in_dir(tempfile::tempdir().unwrap())
    }

    fn in_dir(dir: tempfile::TempDir) -> Tablet {
        let (tx, rx) = mpsc::channel();
        let core = TabulaCore::with_options(
            dir.path().to_path_buf(),
            "test-tab".into(),
            "test".into(),
            SCREEN,
            Arc::new(Rec(Mutex::new(tx))),
            Duration::ZERO, // 테스트에선 mDNS 안 씀
        )
        .unwrap();
        Tablet { core, rx, dir }
    }

    /// 조건에 맞는 상태가 올 때까지 (Rtt·다른 상태는 건너뜀)
    fn wait_state(&self, want: impl Fn(&LinkState) -> bool) -> LinkState {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(Ev::State(s)) if want(&s) => return s,
                Ok(_) => {}
                Err(_) => panic!("state timeout"),
            }
        }
    }

    fn wait_mode(&self, want: HostMode) {
        let deadline = Instant::now() + WAIT;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(Ev::Mode(m)) if m == want => return,
                Ok(_) => {}
                Err(_) => panic!("mode timeout ({want:?})"),
            }
        }
    }
}

fn connected(s: &LinkState) -> bool {
    matches!(s, LinkState::Connected { .. })
}

#[test]
fn pair_mode_stop_and_resume() {
    let mut laptop = Laptop::start();
    let tab = Tablet::new();
    assert_eq!(tab.core.paired_host(), None);

    let uri = laptop.pairing_uri();
    tab.core.pair(uri.clone()).unwrap();
    // 서비스가 pair() 직후 상태를 읽고 판단하니까, 돌아왔을 땐 이미 Connecting이어야 함
    assert!(
        matches!(
            tab.rx.try_recv(),
            Ok(Ev::State(LinkState::Connecting { .. }))
        ),
        "Connecting must be reported before pair() returns"
    );
    assert_eq!(
        tab.wait_state(connected),
        LinkState::Connected {
            host_name: "laptop".into()
        }
    );
    // 접속하자마자 노트북의 현재 모드를 받음
    tab.wait_mode(HostMode::Off);
    let host = tab.core.paired_host().expect("host saved after pairing");
    assert_eq!(host.name, "laptop");
    assert_eq!(host.fingerprint_short, laptop.host.fingerprint.short());

    laptop.server.set_mode(Mode::UniversalControl);
    tab.wait_mode(HostMode::UniversalControl);

    // 같은 QR이 다시 들어와도(화면 회전으로 딥링크를 또 처리하는 등) 연결을 끊지 않음.
    // 다시 띄웠다면 launch()가 Connecting을 동기로 알렸을 것.
    tab.core.pair(uri).unwrap();
    assert!(
        !tab.rx.try_iter().any(|e| matches!(e, Ev::State(_))),
        "re-pairing the connected host must not reconnect"
    );

    // 화면·배터리 변화가 노트북까지 감
    tab.core.set_battery(Some(42), true);
    laptop.wait_event(|e| {
        matches!(
            e,
            ServerEvent::Status {
                battery_pct: Some(42),
                charging: true,
                ..
            }
        )
    });
    tab.core.set_screen(Screen {
        rotation_deg: 90,
        ..SCREEN
    });
    laptop.wait_event(
        |e| matches!(e, ServerEvent::ScreenChanged { screen, .. } if screen.rotation_deg == 90),
    );

    // stop은 Bye로 깔끔하게 끊음
    tab.core.stop();
    tab.wait_state(|s| *s == LinkState::Stopped);
    match laptop.wait_event(|e| matches!(e, ServerEvent::Disconnected { .. })) {
        ServerEvent::Disconnected { reason, .. } => assert_eq!(reason, "closed by device"),
        _ => unreachable!(),
    }

    // 앱을 다시 켠 상황: 같은 디렉터리로 코어를 새로 만들고 토큰 없이 재접속
    let Tablet { core, dir, .. } = tab;
    drop(core);
    let tab = Tablet::in_dir(dir);
    tab.core.start();
    tab.wait_state(connected);
    tab.wait_mode(HostMode::UniversalControl);
}

#[test]
fn laptop_forget_unpairs_tablet() {
    let mut laptop = Laptop::start();
    let tab = Tablet::new();
    tab.core.pair(laptop.pairing_uri()).unwrap();
    tab.wait_state(connected);
    laptop.wait_event(|e| matches!(e, ServerEvent::Connected(_)));

    let id = laptop.server.paired_devices()[0].fingerprint.clone();
    laptop.server.forget(&id[..8]).unwrap();
    match tab.wait_state(|s| matches!(s, LinkState::Unpaired { .. })) {
        LinkState::Unpaired { reason } => assert!(reason.is_some()),
        _ => unreachable!(),
    }
    assert_eq!(tab.core.paired_host(), None, "host.json must be removed");

    // 다시 켜도 재접속하지 않고 QR을 기다림
    tab.core.start();
    assert_eq!(
        tab.wait_state(|s| matches!(s, LinkState::Unpaired { .. })),
        LinkState::Unpaired { reason: None }
    );
}

#[test]
fn used_token_is_rejected() {
    let laptop = Laptop::start();
    let uri = laptop.pairing_uri();
    let first = Tablet::new();
    first.core.pair(uri.clone()).unwrap();
    first.wait_state(connected);

    let second = Tablet::new();
    second.core.pair(uri).unwrap();
    match second.wait_state(|s| matches!(s, LinkState::Unpaired { .. })) {
        LinkState::Unpaired { reason } => assert!(reason.unwrap().contains("QR")),
        _ => unreachable!(),
    }
    assert_eq!(second.core.paired_host(), None);
}

#[test]
fn retries_when_laptop_goes_away() {
    let laptop = Laptop::start();
    let tab = Tablet::new();
    tab.core.pair(laptop.pairing_uri()).unwrap();
    tab.wait_state(connected);
    // 연결돼 있을 때의 retry_now()는 아무 효과가 없어야 함 (서비스가 시작·네트워크 콜백 때 부름)
    tab.core.retry_now();
    tab.core.retry_now();

    // 노트북 데몬이 꺼짐 → 재시도 상태로 (런타임은 살려둬야 종료 알림이 나감)
    laptop.rt.block_on(laptop.server.shutdown());
    match tab.wait_state(|s| matches!(s, LinkState::Retrying { .. })) {
        LinkState::Retrying {
            host_name, in_secs, ..
        } => {
            assert_eq!(host_name, "laptop");
            assert!(in_secs >= 1);
        }
        _ => unreachable!(),
    }
    // 백오프(1초)를 지킴: 아까 retry_now()가 남긴 게 있으면 바로 Connecting이 옴
    if let Ok(Ev::State(s)) = tab.rx.recv_timeout(Duration::from_millis(500)) {
        panic!("backoff skipped by a stale retry_now(): {s:?}");
    }
    // 대기 중일 때의 retry_now()는 바로 깨움
    tab.core.retry_now();
    tab.wait_state(|s| matches!(s, LinkState::Connecting { .. }));
    tab.core.stop();
    tab.wait_state(|s| *s == LinkState::Stopped);
}

#[test]
fn bad_qr_is_an_error() {
    let tab = Tablet::new();
    assert!(matches!(
        tab.core.pair("https://example.com".into()),
        Err(CoreError::BadQr(_))
    ));
}

/// 가짜 주입기: 토큰 한 줄 확인 후 받은 프레임 `(종류, 내용)`을 넘겨줌.
fn fake_injector(token: &'static str) -> (u16, mpsc::Receiver<(u8, Vec<u8>)>) {
    use std::io::{BufRead, Read};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (sock, _) = listener.accept().unwrap();
        let mut r = std::io::BufReader::new(sock);
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        assert_eq!(line.trim_end(), token);
        loop {
            let mut head = [0u8; 3];
            if r.read_exact(&mut head).is_err() {
                break;
            }
            let mut body = vec![0u8; u16::from_be_bytes([head[1], head[2]]) as usize];
            r.read_exact(&mut body).unwrap();
            if tx.send((head[0], body)).is_err() {
                break;
            }
        }
    });
    (port, rx)
}

#[test]
fn uc_input_reaches_the_injector_as_hid_reports() {
    use tabula_proto::hid::{keyboard_report, mouse_report, KEYBOARD_DESCRIPTOR, MOUSE_DESCRIPTOR};
    use tabula_proto::{InputMsg, PrivilegeMethod, ServerMsg};

    let mut laptop = Laptop::start();
    let tab = Tablet::new();
    tab.core.pair(laptop.pairing_uri()).unwrap();
    tab.wait_state(connected);
    let id = match laptop.wait_event(|e| matches!(e, ServerEvent::Connected(_))) {
        ServerEvent::Connected(info) => info.id,
        _ => unreachable!(),
    };

    let (port, frames) = fake_injector("tok");
    assert!(laptop.server.send(
        &id,
        ServerMsg::UseInjector {
            port,
            token: "tok".into()
        }
    ));
    // 장치 두 개: [id][이름 길이][이름][디스크립터]
    let create = |id: u8, name: &str, desc: &[u8]| {
        let mut b = vec![id, name.len() as u8];
        b.extend_from_slice(name.as_bytes());
        b.extend_from_slice(desc);
        (1u8, b)
    };
    let next = || frames.recv_timeout(WAIT).expect("frame");
    assert_eq!(next(), create(1, "tabula mouse", MOUSE_DESCRIPTOR));
    assert_eq!(next(), create(2, "tabula keyboard", KEYBOARD_DESCRIPTOR));
    // 노트북은 태블릿이 입력을 받을 수 있게 된 걸 앎
    laptop.wait_event(|e| {
        matches!(
            e,
            ServerEvent::Status {
                privilege: PrivilegeMethod::HostAdb,
                ..
            }
        )
    });

    for m in [
        InputMsg::Mouse {
            buttons: 1,
            dx: 5,
            dy: -3,
            wheel: -1,
            hwheel: 0,
        },
        InputMsg::Keyboard {
            modifiers: 2,
            keys: [4, 0, 0, 0, 0, 0],
        },
        InputMsg::EdgeReset,
    ] {
        assert!(laptop.server.send_input(&id, m));
    }
    let input = |id: u8, report: &[u8]| {
        let mut b = vec![id];
        b.extend_from_slice(report);
        (2u8, b)
    };
    assert_eq!(next(), input(1, &mouse_report(1, 5, -3, -1, 0)));
    assert_eq!(next(), input(2, &keyboard_report(2, [4, 0, 0, 0, 0, 0])));
    for _ in 0..3 {
        assert_eq!(next(), input(1, &mouse_report(0, -32767, 0, 0, 0)));
    }

    // 같은 주입기를 또 알려줘도 다시 붙지 않음 (새 CREATE가 없어야 함)
    assert!(laptop.server.send(
        &id,
        ServerMsg::UseInjector {
            port,
            token: "tok".into()
        }
    ));
    assert!(laptop.server.send_input(&id, InputMsg::EdgeReset));
    assert_eq!(next().0, 2, "no re-create, straight to input");

    // 멈추면 주입기 연결도 닫혀서 장치가 사라짐
    tab.core.stop();
    let deadline = Instant::now() + WAIT;
    loop {
        match frames.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(_) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("injector connection not closed"),
        }
    }
}

#[test]
fn shizuku_injector_wins_over_laptop_adb() {
    use tabula_proto::{InputMsg, PrivilegeMethod, ServerMsg};

    let mut laptop = Laptop::start();
    let tab = Tablet::new();
    // 노트북에 붙기 전에 알려준 Shizuku 주입기도 붙은 뒤에 적용됨
    let (shizuku_port, shizuku) = fake_injector("shz");
    tab.core.use_local_injector(shizuku_port, "shz".into());
    tab.core.pair(laptop.pairing_uri()).unwrap();
    tab.wait_state(connected);
    let id = match laptop.wait_event(|e| matches!(e, ServerEvent::Connected(_))) {
        ServerEvent::Connected(info) => info.id,
        _ => unreachable!(),
    };
    assert_eq!(shizuku.recv_timeout(WAIT).unwrap().0, 1, "mouse created");
    assert_eq!(shizuku.recv_timeout(WAIT).unwrap().0, 1, "keyboard created");
    laptop.wait_event(|e| {
        matches!(
            e,
            ServerEvent::Status {
                privilege: PrivilegeMethod::Shizuku,
                ..
            }
        )
    });

    // 노트북이 adb 주입기를 알려줘도 안 붙음
    let (adb_port, adb) = fake_injector("adb");
    assert!(laptop.server.send(
        &id,
        ServerMsg::UseInjector {
            port: adb_port,
            token: "adb".into()
        }
    ));
    assert!(laptop.server.send_input(&id, InputMsg::EdgeReset));
    for _ in 0..3 {
        assert_eq!(
            shizuku.recv_timeout(WAIT).unwrap().0,
            2,
            "input goes to Shizuku"
        );
    }
    assert!(
        adb.recv_timeout(Duration::from_millis(300)).is_err(),
        "laptop adb injector must not be used while Shizuku is there"
    );

    // Shizuku가 사라지면 놓고 노트북에 알림
    tab.core.clear_local_injector();
    laptop.wait_event(|e| {
        matches!(
            e,
            ServerEvent::Status {
                privilege: PrivilegeMethod::None,
                ..
            }
        )
    });
    let deadline = Instant::now() + WAIT;
    loop {
        match shizuku.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(_) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("Shizuku injector not released"),
        }
    }
    // 그다음엔 노트북 adb 주입기를 다시 받아들임
    assert!(laptop.server.send(
        &id,
        ServerMsg::UseInjector {
            port: adb_port,
            token: "adb".into()
        }
    ));
    assert_eq!(
        adb.recv_timeout(WAIT).unwrap().0,
        1,
        "adb injector now used"
    );
    tab.core.stop();
}
