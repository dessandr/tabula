//! 기기 신원: 자체서명 인증서 + 키, 그리고 인증서 DER의 SHA-256 지문.

use std::fmt;
use std::fs;
use std::path::Path;

use anyhow::{Context, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine as _;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use sha2::{Digest, Sha256};

/// 인증서 DER의 SHA-256. 문자열로는 base64url(패딩 없음, 43자).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Fingerprint(pub [u8; 32]);

impl Fingerprint {
    pub fn of(der: &[u8]) -> Self {
        Fingerprint(Sha256::digest(der).into())
    }

    pub fn parse(s: &str) -> Result<Self> {
        let v = B64
            .decode(s.trim())
            .context("fingerprint is not base64url")?;
        let arr: [u8; 32] = v
            .try_into()
            .map_err(|_| anyhow::anyhow!("fingerprint must be 32 bytes"))?;
        Ok(Fingerprint(arr))
    }

    /// 사람한테 보여줄 짧은 형태 (앞 8자).
    pub fn short(&self) -> String {
        self.to_string()[..8].to_string()
    }
}

impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&B64.encode(self.0))
    }
}

impl fmt::Debug for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Fingerprint({})", self.short())
    }
}

pub struct Identity {
    pub cert: CertificateDer<'static>,
    key_der: Vec<u8>,
    pub fingerprint: Fingerprint,
}

impl Identity {
    /// 새 자체서명 인증서를 만듦. SAN은 검증에 안 쓰지만 형식상 넣음.
    pub fn generate(name: &str) -> Result<Self> {
        let ck = rcgen::generate_simple_self_signed(vec![name.to_string()])?;
        let cert = ck.cert.der().clone();
        let key_der = ck.signing_key.serialize_der();
        let fingerprint = Fingerprint::of(&cert);
        Ok(Identity {
            cert,
            key_der,
            fingerprint,
        })
    }

    /// `dir/{name}.crt.der`, `dir/{name}.key.der`에서 읽고, 없으면 만들어 저장함.
    pub fn load_or_create(dir: &Path, name: &str) -> Result<Self> {
        let crt = dir.join(format!("{name}.crt.der"));
        let key = dir.join(format!("{name}.key.der"));
        if crt.exists() && key.exists() {
            let cert_bytes = fs::read(&crt).with_context(|| format!("read {}", crt.display()))?;
            let key_der = fs::read(&key).with_context(|| format!("read {}", key.display()))?;
            let fingerprint = Fingerprint::of(&cert_bytes);
            return Ok(Identity {
                cert: CertificateDer::from(cert_bytes),
                key_der,
                fingerprint,
            });
        }
        fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
        let id = Self::generate(name)?;
        fs::write(&crt, id.cert.as_ref())?;
        write_private(&key, &id.key_der)?;
        Ok(id)
    }

    pub fn private_key(&self) -> PrivateKeyDer<'static> {
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.key_der.clone()))
    }
}

#[cfg(unix)]
fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(data)?;
    Ok(())
}

#[cfg(not(unix))]
fn write_private(path: &Path, data: &[u8]) -> Result<()> {
    fs::write(path, data)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_roundtrip_and_persistence() {
        let dir = tempfile::tempdir().unwrap();
        let a = Identity::load_or_create(dir.path(), "host").unwrap();
        let b = Identity::load_or_create(dir.path(), "host").unwrap();
        assert_eq!(a.fingerprint, b.fingerprint);
        let s = a.fingerprint.to_string();
        assert_eq!(s.len(), 43);
        assert_eq!(Fingerprint::parse(&s).unwrap(), a.fingerprint);
    }
}
