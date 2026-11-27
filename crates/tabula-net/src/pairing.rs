//! QR 페어링 제안과 페어링된 기기 목록.

use std::collections::HashMap;
use std::fs;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine as _;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use tabula_proto::{DeviceKind, PROTOCOL_VERSION};

use crate::identity::Fingerprint;

/// QR에 담기는 내용. 예:
/// `tabula://pair?v=1&h=192.168.0.5,10.0.0.2&p=47800&fp=<43자>&t=<22자>&n=jmkang`
#[derive(Debug, Clone, PartialEq)]
pub struct PairingOffer {
    pub hosts: Vec<IpAddr>,
    pub port: u16,
    pub fingerprint: Fingerprint,
    pub token: String,
    pub host_name: String,
}

impl PairingOffer {
    pub fn to_uri(&self) -> String {
        let hosts = self
            .hosts
            .iter()
            .map(|h| h.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let mut u = url::Url::parse("tabula://pair").expect("static url");
        u.query_pairs_mut()
            .append_pair("v", &PROTOCOL_VERSION.to_string())
            .append_pair("h", &hosts)
            .append_pair("p", &self.port.to_string())
            .append_pair("fp", &self.fingerprint.to_string())
            .append_pair("t", &self.token)
            .append_pair("n", &self.host_name);
        u.to_string()
    }

    pub fn from_uri(s: &str) -> Result<Self> {
        let u = url::Url::parse(s.trim()).context("not a URI")?;
        if u.scheme() != "tabula" || u.host_str() != Some("pair") {
            bail!("not a tabula pairing URI");
        }
        let q: HashMap<String, String> = u.query_pairs().into_owned().collect();
        let get = |k: &str| q.get(k).with_context(|| format!("missing `{k}`"));
        let hosts = get("h")?
            .split(',')
            .filter(|s| !s.is_empty())
            .map(|s| {
                s.parse::<IpAddr>()
                    .with_context(|| format!("bad host `{s}`"))
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(PairingOffer {
            hosts,
            port: get("p")?.parse().context("bad port")?,
            fingerprint: Fingerprint::parse(get("fp")?)?,
            token: get("t")?.clone(),
            host_name: q.get("n").cloned().unwrap_or_default(),
        })
    }

    pub fn socket_addrs(&self) -> Vec<SocketAddr> {
        self.hosts
            .iter()
            .map(|ip| SocketAddr::new(*ip, self.port))
            .collect()
    }
}

/// 일회용 페어링 토큰 (128비트).
pub fn new_token() -> String {
    let mut b = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut b);
    B64.encode(b)
}

/// 길이가 같으면 끝까지 비교하는 상수시간 비교.
pub fn token_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PairedDevice {
    /// 기기 인증서 지문 (base64url). 기기 ID로도 씀.
    pub fingerprint: String,
    pub name: String,
    pub kind: DeviceKind,
    /// 유닉스 초
    pub paired_at: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StoreFile {
    devices: Vec<PairedDevice>,
}

/// `~/.config/tabula/paired.json`
pub struct PairedStore {
    path: PathBuf,
    file: StoreFile,
}

impl PairedStore {
    pub fn load(path: &Path) -> Result<Self> {
        let file = if path.exists() {
            let s = fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
            serde_json::from_str(&s).with_context(|| format!("parse {}", path.display()))?
        } else {
            StoreFile::default()
        };
        Ok(PairedStore {
            path: path.to_path_buf(),
            file,
        })
    }

    pub fn save(&self) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_string_pretty(&self.file)?)?;
        fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    pub fn get(&self, fp: &Fingerprint) -> Option<&PairedDevice> {
        let s = fp.to_string();
        self.file.devices.iter().find(|d| d.fingerprint == s)
    }

    pub fn upsert(&mut self, dev: PairedDevice) {
        self.file
            .devices
            .retain(|d| d.fingerprint != dev.fingerprint);
        self.file.devices.push(dev);
    }

    /// 지문 앞부분(예: `tabulad devices`가 보여주는 8자)으로 지움.
    pub fn remove_by_prefix(&mut self, prefix: &str) -> Option<PairedDevice> {
        let idx = self
            .file
            .devices
            .iter()
            .position(|d| d.fingerprint.starts_with(prefix))?;
        Some(self.file.devices.remove(idx))
    }

    pub fn list(&self) -> &[PairedDevice] {
        &self.file.devices
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uri_roundtrip() {
        let offer = PairingOffer {
            hosts: vec!["192.168.0.5".parse().unwrap(), "10.0.0.2".parse().unwrap()],
            port: 47800,
            fingerprint: Fingerprint([7u8; 32]),
            token: new_token(),
            host_name: "jm 노트북".into(),
        };
        let uri = offer.to_uri();
        assert!(uri.starts_with("tabula://pair?"));
        assert_eq!(PairingOffer::from_uri(&uri).unwrap(), offer);
    }

    #[test]
    fn rejects_other_uris() {
        assert!(PairingOffer::from_uri("https://example.com/?h=1.2.3.4").is_err());
    }

    #[test]
    fn token_compare() {
        let t = new_token();
        assert!(token_eq(&t, &t.clone()));
        assert!(!token_eq(&t, &new_token()));
        assert!(!token_eq("abc", "abcd"));
    }

    #[test]
    fn store_persists() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("paired.json");
        let mut s = PairedStore::load(&p).unwrap();
        s.upsert(PairedDevice {
            fingerprint: "AAAA1234rest".into(),
            name: "tab".into(),
            kind: DeviceKind::Tablet,
            paired_at: 1,
        });
        s.save().unwrap();
        let mut s2 = PairedStore::load(&p).unwrap();
        assert_eq!(s2.list().len(), 1);
        assert!(s2.remove_by_prefix("AAAA").is_some());
        assert!(s2.list().is_empty());
    }
}
