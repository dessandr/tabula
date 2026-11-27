//! 태블릿 안 shell 권한 주입기(`android/privileged`의 `InjectorMain`)에 붙어서 UC 입력을
//! 가상 마우스·키보드(`/dev/uhid`)로 넣음.
//!
//! 주입기는 노트북이 adb로 띄우고, 포트와 토큰은 노트북이 `ServerMsg::UseInjector`로 알려줌.
//! 프레임 형식은 `InjectorMain` 주석과 같음: `[종류 u8][길이 u16 BE][내용]`.

use anyhow::{Context, Result};
use tabula_proto::hid::{keyboard_report, mouse_report, KEYBOARD_DESCRIPTOR, MOUSE_DESCRIPTOR};
use tabula_proto::InputMsg;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;

const CREATE: u8 = 1;
const INPUT: u8 = 2;

const MOUSE_ID: u8 = 1;
const KEYBOARD_ID: u8 = 2;

/// 넘어갈 때 커서를 왼쪽 벽에 붙이는 리포트 수 (설계 (a)). 한 번에 -32767씩이라 가속이
/// 최소(1배)여도 몇 번이면 어떤 태블릿 폭이든 넘음.
const EDGE_RESET_REPORTS: usize = 3;

pub(crate) struct Injector {
    pub port: u16,
    pub token: String,
    stream: TcpStream,
}

impl Injector {
    /// 접속해서 토큰을 보내고 가상 마우스·키보드를 만듦.
    pub async fn connect(port: u16, token: &str) -> Result<Injector> {
        let mut stream = TcpStream::connect(("127.0.0.1", port))
            .await
            .with_context(|| format!("connect injector 127.0.0.1:{port}"))?;
        stream.set_nodelay(true)?;
        stream.write_all(format!("{token}\n").as_bytes()).await?;
        let mut me = Injector {
            port,
            token: token.to_string(),
            stream,
        };
        me.create(MOUSE_ID, "tabula mouse", MOUSE_DESCRIPTOR)
            .await?;
        me.create(KEYBOARD_ID, "tabula keyboard", KEYBOARD_DESCRIPTOR)
            .await?;
        Ok(me)
    }

    pub async fn send(&mut self, msg: &InputMsg) -> Result<()> {
        match *msg {
            InputMsg::Mouse {
                buttons,
                dx,
                dy,
                wheel,
                hwheel,
            } => {
                self.input(MOUSE_ID, &mouse_report(buttons, dx, dy, wheel, hwheel))
                    .await
            }
            InputMsg::Keyboard { modifiers, keys } => {
                self.input(KEYBOARD_ID, &keyboard_report(modifiers, keys))
                    .await
            }
            InputMsg::EdgeReset => {
                for _ in 0..EDGE_RESET_REPORTS {
                    self.input(MOUSE_ID, &mouse_report(0, -32767, 0, 0, 0))
                        .await?;
                }
                Ok(())
            }
        }
    }

    async fn create(&mut self, id: u8, name: &str, descriptor: &[u8]) -> Result<()> {
        let mut body = vec![id, name.len() as u8];
        body.extend_from_slice(name.as_bytes());
        body.extend_from_slice(descriptor);
        self.frame(CREATE, &body).await
    }

    async fn input(&mut self, id: u8, report: &[u8]) -> Result<()> {
        let mut body = Vec::with_capacity(1 + report.len());
        body.push(id);
        body.extend_from_slice(report);
        self.frame(INPUT, &body).await
    }

    async fn frame(&mut self, kind: u8, body: &[u8]) -> Result<()> {
        let mut f = Vec::with_capacity(3 + body.len());
        f.push(kind);
        f.extend_from_slice(&(body.len() as u16).to_be_bytes());
        f.extend_from_slice(body);
        self.stream.write_all(&f).await.context("write to injector")
    }
}
