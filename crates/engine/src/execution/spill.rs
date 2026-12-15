use super::Vault;
use aws_lc_rs::{
    aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey},
    rand::{SecureRandom as _, SystemRandom},
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use orbist_system1::{Handle, Output, Page, SpillError, SpillStore, compress};
use secrecy::ExposeSecret;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    ops::Range,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Owner {
    pub user: String,
    pub machine: String,
    pub project: String,
    pub session: String,
    pub operation: String,
    pub revision: u64,
}

pub struct Spills<'a> {
    root: &'a Path,
    key: Option<LessSafeKey>,
    owner: Owner,
    now: u64,
    expires: u64,
    quota: u64,
}
fn random<const N: usize>() -> Result<[u8; N], SpillError> {
    let mut bytes = [0; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| SpillError::Storage)?;
    Ok(bytes)
}

pub(super) const KEY_NAME: &str = "system1-spill-key-v1";

pub fn device_key(vault: &dyn Vault, create: bool) -> Result<[u8; 32], SpillError> {
    let key = if create {
        vault
            .load_or_create(KEY_NAME, &|| {
                let bytes = random::<32>()
                    .map_err(|_| super::VaultError("randomness unavailable".into()))?;
                Ok(B64.encode(bytes).into())
            })
            .map_err(|_| SpillError::Unavailable)?
    } else {
        vault
            .load(KEY_NAME)
            .map_err(|_| SpillError::Unavailable)?
            .ok_or(SpillError::Unavailable)?
    };
    decode_key(key.expose_secret())
}

pub(super) fn decode_key(key: &str) -> Result<[u8; 32], SpillError> {
    B64.decode(key)
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or(SpillError::Unavailable)
}

#[must_use]
pub fn frame(o: &Output) -> Vec<u8> {
    let mut bytes = b"OS1\x01".to_vec();
    bytes.push(u8::from(o.exit.is_some()));
    bytes.extend(o.exit.unwrap_or_default().to_be_bytes());
    for stream in [&o.stdout, &o.stderr] {
        bytes.extend((stream.len() as u64).to_be_bytes());
        bytes.extend(stream);
    }
    bytes
}

fn storage(_: impl std::fmt::Debug) -> SpillError {
    SpillError::Storage
}
fn path(root: &Path, h: &Handle) -> Result<PathBuf, SpillError> {
    if h.0.len() != 32
        || !h
            .0
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err(SpillError::Unavailable);
    }
    Ok(root.join(&h.0))
}
fn cipher(key: &[u8; 32]) -> Option<LessSafeKey> {
    UnboundKey::new(&AES_256_GCM, key)
        .ok()
        .map(LessSafeKey::new)
}

impl<'a> Spills<'a> {
    #[must_use]
    pub fn new(
        root: &'a Path,
        key: [u8; 32],
        owner: Owner,
        now: u64,
        expires: u64,
        quota: u64,
    ) -> Self {
        Self {
            root,
            key: cipher(&key),
            owner,
            now,
            expires,
            quota,
        }
    }
    fn load(&self, h: &Handle) -> Result<Vec<u8>, SpillError> {
        let (owner, bytes) = open(
            self.root,
            self.key.as_ref().ok_or(SpillError::Unavailable)?,
            h,
            self.now,
            self.quota,
        )?;
        if self.owner != owner {
            return Err(SpillError::Unavailable);
        }
        Ok(bytes)
    }
}

pub fn owner(
    root: &Path,
    key: &[u8; 32],
    h: &Handle,
    now: u64,
    quota: u64,
) -> Result<Owner, SpillError> {
    open(
        root,
        &cipher(key).ok_or(SpillError::Unavailable)?,
        h,
        now,
        quota,
    )
    .map(|(owner, _)| owner)
}

fn open(
    root: &Path,
    key: &LessSafeKey,
    h: &Handle,
    now: u64,
    quota: u64,
) -> Result<(Owner, Vec<u8>), SpillError> {
    let file = path(root, h)?;
    let fail = SpillError::Unavailable;
    if !file
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= quota)
    {
        return Err(fail);
    }
    let mut raw = vec![];
    fs::File::open(&file)
        .map_err(|_| fail)?
        .take(quota)
        .read_to_end(&mut raw)
        .map_err(storage)?;
    let (nonce, sealed) = raw.split_at_mut_checked(12).ok_or(fail)?;
    let plain = key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce.try_into().map_err(storage)?),
            Aad::from(h.0.as_bytes()),
            sealed,
        )
        .map_err(|_| fail)?;
    let (len, body) = plain.split_at_checked(4).ok_or(fail)?;
    let size = u32::from_be_bytes(len.try_into().map_err(storage)?);
    let (header, bytes) = body.split_at_checked(size as usize).ok_or(fail)?;
    let (version, expires, owner): (u16, u64, Owner) =
        serde_json::from_slice(header).map_err(storage)?;
    if version != 1 {
        return Err(fail);
    }
    if now >= expires {
        fs::remove_file(file).map_err(storage)?;
        return Err(fail);
    }
    Ok((owner, bytes.to_vec()))
}

#[must_use]
pub fn sweep(root: &Path, key: &[u8; 32], now: u64, quota: u64) -> usize {
    let (Some(key), Ok(entries)) = (cipher(key), fs::read_dir(root)) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| {
            let handle = Handle(entry.file_name().to_string_lossy().into_owned());
            path(root, &handle).is_ok() && {
                let _checked = open(root, &key, &handle, now, quota);
                !entry.path().exists()
            }
        })
        .count()
}

pub fn page(bytes: &[u8], offset: u64, limit: u32) -> Result<Page, SpillError> {
    if !(1..=65536).contains(&limit) || offset > bytes.len() as u64 {
        return Err(SpillError::Range);
    }
    let end = offset
        .checked_add(u64::from(limit))
        .ok_or(SpillError::Range)?
        .min(bytes.len() as u64);
    Ok(Page {
        bytes: bytes
            [usize::try_from(offset).map_err(storage)?..usize::try_from(end).map_err(storage)?]
            .to_vec(),
        next: (end < bytes.len() as u64).then_some(end),
    })
}

impl SpillStore for Spills<'_> {
    fn put(&mut self, original: &Output) -> Result<Handle, SpillError> {
        if self.now >= self.expires
            || [
                &self.owner.user,
                &self.owner.machine,
                &self.owner.project,
                &self.owner.session,
                &self.owner.operation,
            ]
            .iter()
            .any(|s| s.is_empty() || s.len() > 256)
        {
            return Err(SpillError::Unavailable);
        }
        fs::create_dir_all(self.root).map_err(storage)?;
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.root.join(".lock"))
            .map_err(storage)?;
        lock.try_lock().map_err(storage)?;
        let h = Handle(B64.encode(random::<24>()?));
        let nonce = random::<12>()?;
        let header = serde_json::to_vec(&(1, self.expires, &self.owner)).map_err(storage)?;
        let mut data = u32::try_from(header.len())
            .map_err(storage)?
            .to_be_bytes()
            .to_vec();
        data.extend(header);
        data.extend(frame(original));
        let key = self.key.as_ref().ok_or(SpillError::Storage)?;
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(h.0.as_bytes()),
            &mut data,
        )
        .map_err(storage)?;
        let mut used = data.len() as u64 + 12;
        for entry in fs::read_dir(self.root).map_err(storage)? {
            let entry = entry.map_err(storage)?;
            let handle = Handle(entry.file_name().to_string_lossy().into_owned());
            if path(self.root, &handle).is_ok() {
                let _checked = open(self.root, key, &handle, self.now, self.quota);
                if !entry.path().try_exists().map_err(storage)? {
                    continue;
                }
            }
            let meta = entry.metadata().map_err(storage)?;
            used = used.saturating_add(meta.len());
        }
        if used > self.quota {
            return Err(SpillError::Storage);
        }
        let mut file = NamedTempFile::new_in(self.root).map_err(storage)?;
        file.write_all(&nonce).map_err(storage)?;
        file.write_all(&data).map_err(storage)?;
        file.as_file().sync_all().map_err(storage)?;
        file.persist_noclobber(path(self.root, &h)?)
            .map_err(storage)?;
        Ok(h)
    }
    fn read(&self, h: &Handle, offset: u64, limit: u32) -> Result<Page, SpillError> {
        page(&self.load(h)?, offset, limit)
    }
    fn remove(&mut self, h: &Handle) -> Result<(), SpillError> {
        self.load(h)?;
        fs::remove_file(path(self.root, h)?).map_err(storage)
    }
}

pub fn compact(
    store: &mut dyn SpillStore,
    original: &Output,
    target: u32,
    spans: Option<&[Range<u32>]>,
) -> (Output, Option<Handle>) {
    let mut reduced = compress(original, target, spans);
    if reduced != *original
        && let Ok(h) = store.put(original)
    {
        let reference = format!("\n[system1_requery {}]\n", h.0);
        if reduced.stdout.len() + reduced.stderr.len() + reference.len()
            < original.stdout.len() + original.stderr.len()
        {
            let stream = if reduced.stdout.is_empty() {
                &mut reduced.stderr
            } else {
                &mut reduced.stdout
            };
            stream.extend(reference.as_bytes());
            return (reduced, Some(h));
        }
        let _removed = store.remove(&h);
    }
    (original.clone(), None)
}

impl Spills<'_> {
    pub fn model_page(
        &self,
        h: &Handle,
        offset: u64,
        limit: u32,
        scrubber: &super::Scrubber,
    ) -> Result<Page, SpillError> {
        let raw = self.load(h)?;
        let mut body = raw.get(9..).ok_or(SpillError::Storage)?;
        let mut view = String::new();
        for label in ["stdout", "stderr"] {
            let (len, rest) = body.split_at_checked(8).ok_or(SpillError::Storage)?;
            let size = usize::try_from(u64::from_be_bytes(len.try_into().map_err(storage)?))
                .map_err(storage)?;
            let (text, next) = rest.split_at_checked(size).ok_or(SpillError::Storage)?;
            body = next;
            view.push_str(label);
            view.push('\n');
            for line in std::str::from_utf8(text).map_err(storage)?.lines() {
                view.push_str(&permitted(line, scrubber));
                view.push('\n');
            }
        }
        page(view.as_bytes(), offset, limit)
    }
}

fn permitted(line: &str, scrubber: &super::Scrubber) -> String {
    const SENSITIVE: [&str; 7] = [
        "key",
        "token",
        "secret",
        "password",
        "passwd",
        "bearer",
        "authorization",
    ];
    let lower = line.to_ascii_lowercase();
    if status(line).is_none() || SENSITIVE.iter().any(|word| lower.contains(word)) {
        return "[withheld]".into();
    }
    match scrubber.text(line).value() {
        serde_json::Value::String(text) if text.len() <= 2048 => text.clone(),
        _ => "[withheld]".into(),
    }
}

pub(super) fn status(line: &str) -> Option<&'static str> {
    match line.split_once(':').map_or(line, |(s, _)| s) {
        "error" | "fatal" | "panic" => Some("error"),
        "warning" | "warn" => Some("warning"),
        "ok" | "passed" => Some("ok"),
        _ => None,
    }
}
