//! 노트북 서버와 가짜 태블릿을 한 프로세스에서 붙여보는 테스트.

use std::time::Duration;

use tabula_net::client::{connect, ClientError, ClientOptions};
use tabula_net::server::{Server, ServerEvent, ServerOptions};
use tabula_net::{Identity, PairedStore};
use tabula_proto::{ClientMsg, DeviceKind, ErrorCode, Mode, ScreenInfo, ServerMsg};

fn opts(name: &str) -> ClientOptions {
    ClientOptions {
        device_name: name.into(),
        kind: DeviceKind::Tablet,
        screen: ScreenInfo {
            width_px: 2560,
            height_px: 1600,
            density_dpi: 320,
            rotation_deg: 0,
        },
        app_version: "test".into(),
    }
}

async fn next_event(rx: &mut tokio::sync::mpsc::UnboundedReceiver<ServerEvent>) -> ServerEvent {
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("event timeout")
        .expect("events closed")
}

async fn expect_msg(s: &mut tabula_net::client::Session) -> ServerMsg {
    tokio::time::timeout(Duration::from_secs(5), s.recv())
        .await
        .expect("msg timeout")
        .expect("session closed")
}

#[tokio::test]
async fn pair_reconnect_mode_and_reject() {
    let dir = tempfile::tempdir().unwrap();
    let host = Identity::load_or_create(dir.path(), "host").unwrap();
    let tablet = Identity::generate("tablet").unwrap();
    let stranger = Identity::generate("stranger").unwrap();
    let store = PairedStore::load(&dir.path().join("paired.json")).unwrap();

    let (server, mut events) = Server::bind(
        &host,
        store,
        ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            host_name: "test-host".into(),
        },
    )
    .unwrap();
    let addr = server.local_addr().unwrap();
    let srv = server.clone();
    tokio::spawn(async move { srv.run().await });

    // 1) 토큰 없이 처음 붙으면 NotPaired
    let r = connect(&tablet, host.fingerprint, &[addr], None, &opts("Tab")).await;
    assert!(
        matches!(r, Err(ClientError::NotPaired)),
        "got {:?}",
        r.err()
    );

    // 2) 토큰으로 페어링
    let token = server.start_pairing(Duration::from_secs(60));
    let mut s = connect(
        &tablet,
        host.fingerprint,
        &[addr],
        Some(&token),
        &opts("Tab"),
    )
    .await
    .unwrap();
    assert!(s.newly_paired);
    assert_eq!(s.host_name, "test-host");
    assert!(matches!(
        next_event(&mut events).await,
        ServerEvent::Paired { .. }
    ));
    assert!(matches!(
        next_event(&mut events).await,
        ServerEvent::Connected(_)
    ));
    assert_eq!(expect_msg(&mut s).await, ServerMsg::SetMode(Mode::Off));
    assert!(!server.pairing_active(), "token must be single-use");

    // 3) 핑퐁 + 모드 변경 브로드캐스트
    s.send(ClientMsg::Ping {
        seq: 7,
        sent_us: 123,
    })
    .unwrap();
    assert_eq!(
        expect_msg(&mut s).await,
        ServerMsg::Pong {
            seq: 7,
            sent_us: 123
        }
    );
    server.set_mode(Mode::UniversalControl);
    assert_eq!(
        expect_msg(&mut s).await,
        ServerMsg::SetMode(Mode::UniversalControl)
    );
    s.close().await;
    // Bye가 실제로 닿았으면 연결 끊김이 아니라 정상 종료로 기록됨
    match next_event(&mut events).await {
        ServerEvent::Disconnected { reason, .. } => assert_eq!(reason, "closed by device"),
        other => panic!("expected Disconnected, got {other:?}"),
    }

    // 4) 재연결은 토큰 없이 됨
    let mut s2 = connect(&tablet, host.fingerprint, &[addr], None, &opts("Tab"))
        .await
        .unwrap();
    assert!(!s2.newly_paired);
    assert_eq!(
        expect_msg(&mut s2).await,
        ServerMsg::SetMode(Mode::UniversalControl)
    );
    s2.close().await;

    // 5) 다 쓴 토큰을 다른 기기가 재사용하면 거절
    let r = connect(
        &stranger,
        host.fingerprint,
        &[addr],
        Some(&token),
        &opts("Evil"),
    )
    .await;
    assert!(
        matches!(r, Err(ClientError::PairingRejected)),
        "got {:?}",
        r.err()
    );

    // 6) 지문이 다른 서버엔 안 붙음
    let wrong = Identity::generate("other").unwrap().fingerprint;
    let r = connect(&tablet, wrong, &[addr], None, &opts("Tab")).await;
    assert!(r.is_err());

    assert_eq!(server.paired_devices().len(), 1);
    server.close();
}

#[tokio::test]
async fn reconnect_replaces_stale_connection() {
    let dir = tempfile::tempdir().unwrap();
    let host = Identity::load_or_create(dir.path(), "host").unwrap();
    let tablet = Identity::generate("tablet").unwrap();
    let store = PairedStore::load(&dir.path().join("paired.json")).unwrap();
    let (server, mut events) = Server::bind(
        &host,
        store,
        ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            host_name: "h".into(),
        },
    )
    .unwrap();
    let addr = server.local_addr().unwrap();
    let srv = server.clone();
    tokio::spawn(async move { srv.run().await });

    let token = server.start_pairing(Duration::from_secs(60));
    let mut first = connect(
        &tablet,
        host.fingerprint,
        &[addr],
        Some(&token),
        &opts("Tab"),
    )
    .await
    .unwrap();
    let _ = expect_msg(&mut first).await; // SetMode
                                          // 끊김 알림 없이 같은 기기가 다시 붙음 (와이파이 전환 상황)
    let mut second = connect(&tablet, host.fingerprint, &[addr], None, &opts("Tab"))
        .await
        .unwrap();
    let _ = expect_msg(&mut second).await;

    // 예전 세션은 서버가 닫아줌
    let closed = tokio::time::timeout(Duration::from_secs(5), first.recv())
        .await
        .expect("old session not closed");
    assert!(closed.is_none());
    // 예전 연결이 정리돼도 새 연결은 목록에 남아 있어야 함
    loop {
        if let ServerEvent::Disconnected { .. } = next_event(&mut events).await {
            break;
        }
    }
    assert_eq!(server.connected().len(), 1);
    server.set_mode(Mode::Sidecar);
    assert_eq!(
        expect_msg(&mut second).await,
        ServerMsg::SetMode(Mode::Sidecar)
    );
    server.close();
}

#[tokio::test]
async fn forget_closes_connection() {
    let dir = tempfile::tempdir().unwrap();
    let host = Identity::load_or_create(dir.path(), "host").unwrap();
    let tablet = Identity::generate("tablet").unwrap();
    let store = PairedStore::load(&dir.path().join("paired.json")).unwrap();
    let (server, mut events) = Server::bind(
        &host,
        store,
        ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            host_name: "h".into(),
        },
    )
    .unwrap();
    let addr = server.local_addr().unwrap();
    let srv = server.clone();
    tokio::spawn(async move { srv.run().await });

    let token = server.start_pairing(Duration::from_secs(60));
    let mut s = connect(
        &tablet,
        host.fingerprint,
        &[addr],
        Some(&token),
        &opts("Tab"),
    )
    .await
    .unwrap();
    let _ = expect_msg(&mut s).await; // SetMode

    let prefix = tablet.fingerprint.short();
    assert!(server.forget(&prefix).unwrap().is_some());

    // 태블릿은 이유를 먼저 받고
    assert!(matches!(
        expect_msg(&mut s).await,
        ServerMsg::Error {
            code: ErrorCode::NotPaired,
            ..
        }
    ));
    // 태블릿이 아무것도 안 해도 노트북이 연결을 닫음
    tokio::time::timeout(Duration::from_secs(5), s.conn.closed())
        .await
        .expect("host did not close the forgotten device's connection");
    loop {
        if let ServerEvent::Disconnected { .. } = next_event(&mut events).await {
            break;
        }
    }
    assert!(server.connected().is_empty());

    // 다시 붙으려면 새 QR이 필요함
    let r = connect(&tablet, host.fingerprint, &[addr], None, &opts("Tab")).await;
    assert!(
        matches!(r, Err(ClientError::NotPaired)),
        "got {:?}",
        r.err()
    );
    server.close();
}

#[tokio::test]
async fn input_stream_and_targeted_control() {
    use tabula_proto::InputMsg;
    let dir = tempfile::tempdir().unwrap();
    let host = Identity::load_or_create(dir.path(), "host").unwrap();
    let tablet = Identity::generate("tablet").unwrap();
    let store = PairedStore::load(&dir.path().join("paired.json")).unwrap();
    let (server, mut events) = Server::bind(
        &host,
        store,
        ServerOptions {
            bind: "127.0.0.1:0".parse().unwrap(),
            host_name: "h".into(),
        },
    )
    .unwrap();
    let addr = server.local_addr().unwrap();
    let srv = server.clone();
    tokio::spawn(async move { srv.run().await });

    let token = server.start_pairing(Duration::from_secs(60));
    let mut s = connect(
        &tablet,
        host.fingerprint,
        &[addr],
        Some(&token),
        &opts("Tab"),
    )
    .await
    .unwrap();
    let _ = expect_msg(&mut s).await; // SetMode
    let id = loop {
        if let ServerEvent::Connected(info) = next_event(&mut events).await {
            break info.id;
        }
    };
    let mut input = s.take_input().expect("input receiver");
    assert!(s.take_input().is_none(), "only once");

    // 특정 기기에 제어 메시지
    assert!(server.send(
        &id,
        ServerMsg::UseInjector {
            port: 4242,
            token: "t".into()
        }
    ));
    assert_eq!(
        expect_msg(&mut s).await,
        ServerMsg::UseInjector {
            port: 4242,
            token: "t".into()
        }
    );
    assert!(!server.send("nope", ServerMsg::Pong { seq: 0, sent_us: 0 }));

    // 입력은 순서대로, 많이 보내도 다 옴
    let sent: Vec<InputMsg> = std::iter::once(InputMsg::EdgeReset)
        .chain((0..500).map(|i| InputMsg::Mouse {
            buttons: 0,
            dx: i,
            dy: -i,
            wheel: 0,
            hwheel: 0,
        }))
        .chain(std::iter::once(InputMsg::Keyboard {
            modifiers: 1,
            keys: [4, 0, 0, 0, 0, 0],
        }))
        .collect();
    for m in &sent {
        assert!(server.send_input(&id, m.clone()));
    }
    for want in &sent {
        let got = tokio::time::timeout(Duration::from_secs(5), input.recv())
            .await
            .expect("input timeout")
            .expect("input closed");
        assert_eq!(&got, want);
    }
    assert!(!server.send_input("nope", InputMsg::EdgeReset));
    s.close().await;
    server.close();
}
