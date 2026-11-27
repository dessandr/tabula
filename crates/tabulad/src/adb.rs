//! 태블릿 안에 shell 권한 입력 주입기를 adb로 띄움 (설계 결정 1의 백업 경로).
//!
//! 주입기는 태블릿 앱 APK 안의 `org.tabula.mobile.privileged.InjectorMain`이고, `app_process`로
//! shell 권한을 얻음. 첫 줄에 `TABULA_INJECTOR <포트> <토큰>`을 찍으면 그걸 태블릿 앱에
//! 알려줌. 이 프로세스(adb)를 끝내면 주입기도 표준입력이 닫혀서 같이 끝남.
//!
//! adb 기기가 여러 대면 `TABULA_ADB_SERIAL`로 고름.

use std::process::Stdio;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, ChildStdin, Command};
use tracing::debug;

const PKG: &str = "org.tabula.mobile";
const MAIN: &str = "org.tabula.mobile.privileged.InjectorMain";
const START_TIMEOUT: Duration = Duration::from_secs(10);

pub struct Injector {
    child: Child,
    /// 닫으면 주입기가 끝나니까 들고만 있음
    _stdin: ChildStdin,
    pub serial: String,
    pub port: u16,
    pub token: String,
}

impl Injector {
    /// 주입기(정확히는 그걸 띄운 adb)가 끝날 때까지 기다림
    pub async fn exited(&mut self) -> std::io::Result<std::process::ExitStatus> {
        self.child.wait().await
    }
}

pub async fn launch() -> Result<Injector> {
    let serial = match std::env::var("TABULA_ADB_SERIAL") {
        Ok(s) if !s.is_empty() => s,
        _ => single_device().await?,
    };
    let out = Command::new("adb")
        .args(["-s", &serial, "shell", "pm", "path", PKG])
        .output()
        .await
        .context("run adb (is it installed?)")?;
    let path = String::from_utf8_lossy(&out.stdout)
        .lines()
        .find_map(|l| l.trim().strip_prefix("package:").map(str::to_string))
        .with_context(|| format!("tabula app is not installed on {serial}"))?;

    let mut child = Command::new("adb")
        .args([
            "-s",
            &serial,
            "shell",
            &format!("CLASSPATH={path} app_process / {MAIN}"),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .context("spawn adb shell")?;
    let stdin = child.stdin.take().expect("piped");
    let mut stdout = BufReader::new(child.stdout.take().expect("piped")).lines();
    let stderr = child.stderr.take().expect("piped");
    tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            debug!(target: "injector", "{}", l.trim_end());
        }
    });

    let first = tokio::time::timeout(START_TIMEOUT, async {
        while let Some(l) = stdout.next_line().await? {
            if let Some(rest) = l.trim().strip_prefix("TABULA_INJECTOR ") {
                return Ok::<_, std::io::Error>(Some(rest.to_string()));
            }
        }
        Ok(None)
    })
    .await
    .context("injector did not start in time")??
    .context("injector exited before announcing its port")?;
    let mut it = first.split_whitespace();
    let (Some(port), Some(token)) = (it.next(), it.next()) else {
        bail!("bad injector banner: {first}");
    };
    let port = port.parse().context("bad injector port")?;
    // 이후 표준출력은 안 쓰지만 막히지 않게 비워둠
    tokio::spawn(async move { while let Ok(Some(_)) = stdout.next_line().await {} });
    Ok(Injector {
        child,
        _stdin: stdin,
        serial,
        port,
        token: token.to_string(),
    })
}

async fn single_device() -> Result<String> {
    let out = Command::new("adb")
        .arg("devices")
        .output()
        .await
        .context("run adb (is it installed?)")?;
    let devices: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .skip(1)
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            match (f.next(), f.next()) {
                (Some(serial), Some("device")) => Some(serial.to_string()),
                _ => None,
            }
        })
        .collect();
    match devices.as_slice() {
        [one] => Ok(one.clone()),
        [] => bail!("no adb device: plug the tablet in over USB or `adb connect` it"),
        _ => bail!("several adb devices ({devices:?}); set TABULA_ADB_SERIAL"),
    }
}
