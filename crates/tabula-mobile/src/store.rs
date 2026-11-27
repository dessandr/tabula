//! 페어링된 노트북 정보: `<data_dir>/host.json`. 기기 인증서는 같은 디렉터리의 `device.{crt,key}.der`.

use std::fs;
use std::io::ErrorKind;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use tracing::warn;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct SavedHost {
    /// 노트북 인증서 지문 (base64url)
    pub fp: String,
    pub name: String,
    /// 마지막으로 알던 주소들. mDNS로 못 찾을 때 씀.
    pub addrs: Vec<SocketAddr>,
}

pub(crate) struct Store {
    path: PathBuf,
}

impl Store {
    pub fn new(dir: &Path) -> Self {
        Store {
            path: dir.join("host.json"),
        }
    }

    /// 없거나 깨졌으면 `None` (깨진 건 로그만 남김).
    pub fn load(&self) -> Option<SavedHost> {
        let s = match fs::read_to_string(&self.path) {
            Ok(s) => s,
            Err(e) if e.kind() == ErrorKind::NotFound => return None,
            Err(e) => {
                warn!("read {}: {e}", self.path.display());
                return None;
            }
        };
        match serde_json::from_str(&s) {
            Ok(h) => Some(h),
            Err(e) => {
                warn!("parse {}: {e}", self.path.display());
                None
            }
        }
    }

    pub fn save(&self, host: &SavedHost) -> Result<()> {
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_string_pretty(host)?)
            .with_context(|| format!("write {}", tmp.display()))?;
        fs::rename(&tmp, &self.path).with_context(|| format!("rename to {}", self.path.display()))
    }

    pub fn delete(&self) -> Result<()> {
        match fs::remove_file(&self.path) {
            Err(e) if e.kind() != ErrorKind::NotFound => {
                Err(e).with_context(|| format!("remove {}", self.path.display()))
            }
            _ => Ok(()),
        }
    }
}
