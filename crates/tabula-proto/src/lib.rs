//! tabula 와이어 포맷.
//!
//! 노트북 데몬(`tabulad`)과 태블릿 쪽 Rust 코어(`tabula-mobile`, 안드에서 uniffi로 불림)가
//! 같은 크레이트를 써서 스키마가 어긋나지 않게 함.
//!
//! 프레임 = `u32` 리틀엔디언 길이 + postcard 페이로드. QUIC 신뢰 스트림 위에서 씀.

use serde::{Deserialize, Serialize};

pub mod hid;

/// 호환성 판단 기준. 메시지 enum에 변형을 *추가*만 하면 그대로 두고,
/// 기존 변형의 필드를 바꾸면 올림 (postcard는 필드 순서 기반이라서).
pub const PROTOCOL_VERSION: u16 = 1;

/// QUIC ALPN.
pub const ALPN: &[u8] = b"tabula/1";

/// 기본 UDP 포트.
pub const DEFAULT_PORT: u16 = 47800;

/// mDNS 서비스 타입.
pub const MDNS_SERVICE: &str = "_tabula._udp.local.";

/// 프레임 하나의 최대 크기 (클립보드 이미지 같은 큰 건 별도 스트림으로 보냄).
pub const MAX_FRAME: usize = 1 << 20;

// ───────────────────────────── 공통 타입 ─────────────────────────────

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DeviceKind {
    Tablet,
    Phone,
}

/// 패키지 전체 모드. GNOME 빠른 설정 토글과 1:1.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Mode {
    #[default]
    Off,
    UniversalControl,
    Sidecar,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::UniversalControl => "uc",
            Mode::Sidecar => "sidecar",
        }
    }

    pub fn parse(s: &str) -> Option<Mode> {
        match s {
            "off" => Some(Mode::Off),
            "uc" | "universal-control" => Some(Mode::UniversalControl),
            "sidecar" => Some(Mode::Sidecar),
            _ => None,
        }
    }
}

/// 태블릿 화면 정보. 사이드카 가상 모니터 크기와 UC 데드레코닝의 W에 씀.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenInfo {
    pub width_px: u32,
    pub height_px: u32,
    pub density_dpi: u32,
    /// 0, 90, 180, 270
    pub rotation_deg: u16,
}

/// 태블릿이 shell 권한을 어떻게 얻었는지.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrivilegeMethod {
    None,
    Shizuku,
    /// 노트북이 adb로 띄운 서버 (백업 경로)
    HostAdb,
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorCode {
    IncompatibleVersion,
    NotPaired,
    BadToken,
    PairingClosed,
    Internal,
}

// ─────────────────────── 제어 스트림: 태블릿 → 노트북 ───────────────────────

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum ClientMsg {
    /// 연결 직후 첫 메시지.
    Hello {
        protocol: u16,
        device_name: String,
        kind: DeviceKind,
        screen: ScreenInfo,
        app_version: String,
    },
    /// 처음 페어링할 때만. QR에 들어 있던 일회용 토큰.
    Pair {
        token: String,
    },
    Ping {
        seq: u32,
        sent_us: u64,
    },
    Status {
        battery_pct: Option<u8>,
        charging: bool,
        privilege: PrivilegeMethod,
    },
    ScreenChanged(ScreenInfo),
    Bye,
}

// ─────────────────────── 제어 스트림: 노트북 → 태블릿 ───────────────────────

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum ServerMsg {
    Welcome {
        protocol: u16,
        host_name: String,
        /// true면 이미 페어링된 기기. false면 다음에 Pair를 보내야 함.
        paired: bool,
    },
    PairResult {
        ok: bool,
    },
    Pong {
        seq: u32,
        sent_us: u64,
    },
    SetMode(Mode),
    Error {
        code: ErrorCode,
        message: String,
    },
    /// 노트북이 adb로 띄운 shell 권한 주입기(태블릿 안 127.0.0.1:port)에 붙으라는 안내.
    /// 토큰은 주입기가 만든 일회성 값이라 이 연결(인증된 QUIC)로만 전달됨.
    UseInjector {
        port: u16,
        token: String,
    },
}

// ─────────────────── 입력 스트림 (M1부터 씀, 노트북 → 태블릿) ───────────────────

/// UC 입력. 노트북 → 태블릿 입력 스트림(제어와 별개, 우선순위 높음)으로 감.
/// 태블릿이 [`hid`]의 리포트로 바꿔서 가상 마우스·키보드에 씀.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum InputMsg {
    /// 상대이동 마우스: 버튼 비트(1=L, 2=R, 4=M), dx, dy, 세로/가로 휠.
    Mouse {
        buttons: u8,
        dx: i16,
        dy: i16,
        wheel: i8,
        hwheel: i8,
    },
    /// HID 키보드 부트 리포트: 수정키 비트 + 최대 6키 usage.
    Keyboard { modifiers: u8, keys: [u8; 6] },
    /// UC 진입 직후 커서를 왼쪽 벽에 붙이는 리셋 (데드레코닝 (a)단계).
    EdgeReset,
}

// ───────────────────────────── 프레이밍 ─────────────────────────────

#[derive(Debug, thiserror::Error)]
pub enum CodecError {
    #[error("frame too large: {0} bytes")]
    TooLarge(usize),
    #[error("postcard: {0}")]
    Postcard(#[from] postcard::Error),
}

/// 메시지를 `[len:u32 LE][payload]` 프레임으로 직렬화.
pub fn encode_frame<T: Serialize>(msg: &T) -> Result<Vec<u8>, CodecError> {
    let payload = postcard::to_stdvec(msg)?;
    if payload.len() > MAX_FRAME {
        return Err(CodecError::TooLarge(payload.len()));
    }
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

/// 프레임 헤더(4바이트)에서 페이로드 길이를 읽음.
pub fn frame_len(header: [u8; 4]) -> Result<usize, CodecError> {
    let n = u32::from_le_bytes(header) as usize;
    if n > MAX_FRAME {
        return Err(CodecError::TooLarge(n));
    }
    Ok(n)
}

/// 페이로드만 역직렬화.
pub fn decode_payload<'a, T: Deserialize<'a>>(payload: &'a [u8]) -> Result<T, CodecError> {
    Ok(postcard::from_bytes(payload)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_client_msg() {
        let m = ClientMsg::Hello {
            protocol: PROTOCOL_VERSION,
            device_name: "Galaxy Tab".into(),
            kind: DeviceKind::Tablet,
            screen: ScreenInfo {
                width_px: 2560,
                height_px: 1600,
                density_dpi: 320,
                rotation_deg: 0,
            },
            app_version: "0.1.0".into(),
        };
        let f = encode_frame(&m).unwrap();
        let n = frame_len(f[..4].try_into().unwrap()).unwrap();
        assert_eq!(n, f.len() - 4);
        let back: ClientMsg = decode_payload(&f[4..]).unwrap();
        assert_eq!(back, m);
    }

    #[test]
    fn mode_strings() {
        for m in [Mode::Off, Mode::UniversalControl, Mode::Sidecar] {
            assert_eq!(Mode::parse(m.as_str()), Some(m));
        }
    }

    #[test]
    fn rejects_huge_frame() {
        assert!(frame_len(((MAX_FRAME + 1) as u32).to_le_bytes()).is_err());
    }
}
