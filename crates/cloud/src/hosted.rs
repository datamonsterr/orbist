use crate::{Id, Reason, Req, remote::Remote, unhex};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305,
    aead::{Aead, Payload},
};
use std::cell::Cell;

pub(crate) struct Hosted {
    pub link: Remote,
    pub workspace: Id,
    pub version: Cell<u64>,
}

impl Hosted {
    fn path(&self) -> String {
        orbist_trace::skip!("Opaque workspace path for the sealed store");
        format!("/v1/workspaces/{}/store", self.workspace.get())
    }
    fn cipher(&self) -> Result<XChaCha20Poly1305, Reason> {
        orbist_trace::skip!("Never trace store keys");
        let key = zeroize::Zeroizing::new(unhex(&self.link.auth.secrets.secret("store-key")?)?);
        Ok(XChaCha20Poly1305::new((&*key).into()))
    }
    pub fn read(&self) -> Result<Option<Vec<u8>>, Reason> {
        orbist_trace::skip!("Encrypted reads are verified before migration progress is recorded");
        let cipher = self.cipher()?;
        let response = self.link.call(Req::new("GET", self.path()), None)?;
        if response.status == 204 && self.version.get() == 0 {
            return Ok(None);
        }
        if response.status != 200 {
            return Err(Reason::Unavailable);
        }
        let (prefix, body) = response.body.split_at_checked(8).ok_or(Reason::Corrupt)?;
        let version = u64::from_be_bytes(prefix.try_into().map_err(|_| Reason::Corrupt)?);
        if version == 0 || version < self.version.get() {
            return Err(Reason::Stale);
        }
        let (nonce, msg) = body.split_at_checked(24).ok_or(Reason::Corrupt)?;
        let nonce: &[u8; 24] = nonce.try_into().map_err(|_| Reason::Corrupt)?;
        let bytes = cipher
            .decrypt(nonce.into(), Payload { msg, aad: prefix })
            .map_err(|_| Reason::Corrupt)?;
        self.version.set(version);
        Ok(Some(bytes))
    }
    pub fn write(&self, bytes: &[u8]) -> Result<(), Reason> {
        orbist_trace::event!("cloud.store.publish");
        let old = self.version.get();
        let next = old.checked_add(1).ok_or(Reason::Stale)?;
        let nonce = crate::random::<24>();
        let mut body = nonce.to_vec();
        body.extend(
            self.cipher()?
                .encrypt(
                    (&nonce).into(),
                    Payload {
                        msg: bytes,
                        aad: &next.to_be_bytes(),
                    },
                )
                .map_err(|_| Reason::Corrupt)?,
        );
        let request = Req::new("PUT", self.path())
            .header("x-orbist-version", old.to_string())
            .body(body);
        match self.link.call(request, None)?.status {
            204 => {
                self.version.set(next);
                Ok(())
            }
            409 | 412 => Err(Reason::Conflict),
            _ => Err(Reason::Unavailable),
        }
    }
}
