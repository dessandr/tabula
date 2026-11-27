//! tabulad — tabula 노트북 데몬.
//!
//! ```text
//! tabulad run [--pair]        데몬 실행 (systemd 유저 서비스로 돌릴 예정)
//! tabulad pair                실행 중인 데몬에 페어링을 열고 QR 출력
//! tabulad status              모드·페어링·연결 상태
//! tabulad mode off|uc|sidecar 모드 변경
//! tabulad devices             페어링된 기기
//! tabulad forget <id>         페어링 해제
//! tabulad dev-client [URI]    가짜 태블릿으로 접속 (안드 앱 없이 테스트)
//! ```

mod adb;
mod app;
mod dbus;
mod devclient;
mod qr;
mod uc;

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use tabula_proto::DEFAULT_PORT;

#[derive(Parser)]
#[command(name = "tabulad", version, about = "tabula 노트북 데몬")]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// 데몬 실행 (기본값)
    Run {
        #[arg(long, default_value_t = DEFAULT_PORT)]
        port: u16,
        /// 시작하자마자 페어링 QR을 터미널에 띄움
        #[arg(long)]
        pair: bool,
        /// D-Bus 없이 실행 (GNOME 확장·CLI 제어 불가)
        #[arg(long)]
        no_dbus: bool,
    },
    /// 실행 중인 데몬에 페어링을 열고 QR 출력 (5분간 유효, 한 번만 씀)
    Pair,
    /// 모드·페어링·연결 상태
    Status,
    /// 모드 변경: off | uc | sidecar
    Mode { mode: String },
    /// 페어링된 기기 목록
    Devices,
    /// 페어링 해제 (기기 ID 앞부분)
    Forget { id: String },
    /// 가짜 태블릿으로 접속해서 연결 테스트
    DevClient {
        /// 처음 페어링할 때: `tabulad pair`가 출력한 tabula://pair?... URI
        uri: Option<String>,
        #[arg(long, default_value = "dev-tablet")]
        name: String,
    },
}

/// `~/.config/tabula`, `~/.local/share/tabula`
pub struct Dirs {
    pub config: PathBuf,
    pub data: PathBuf,
}

pub fn dirs() -> Result<Dirs> {
    let p =
        directories::ProjectDirs::from("", "", "tabula").context("cannot find home directory")?;
    Ok(Dirs {
        config: p.config_dir().to_path_buf(),
        data: p.data_dir().to_path_buf(),
    })
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,quinn=warn".into()),
        )
        .with_target(false)
        .init();

    let cli = Cli::parse();
    match cli.cmd.unwrap_or(Cmd::Run {
        port: DEFAULT_PORT,
        pair: false,
        no_dbus: false,
    }) {
        Cmd::Run {
            port,
            pair,
            no_dbus,
        } => app::run(port, pair, no_dbus).await,
        Cmd::Pair => dbus::cli_pair().await,
        Cmd::Status => dbus::cli_status().await,
        Cmd::Mode { mode } => dbus::cli_set_mode(&mode).await,
        Cmd::Devices => dbus::cli_devices().await,
        Cmd::Forget { id } => dbus::cli_forget(&id).await,
        Cmd::DevClient { uri, name } => devclient::run(uri, name).await,
    }
}
