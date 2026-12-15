use crate::Reason;
use std::{collections::BTreeMap, path::PathBuf, sync::Mutex};
use zeroize::Zeroizing;

pub trait Secrets: Send + Sync {
    fn secret(&self, name: &str) -> Result<Zeroizing<String>, Reason>;
}

fn valid(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        && !name.starts_with('.')
}

pub struct DirSecrets(PathBuf);
impl DirSecrets {
    #[must_use]
    pub fn new(directory: PathBuf) -> Self {
        Self(directory)
    }
}
impl Secrets for DirSecrets {
    fn secret(&self, name: &str) -> Result<Zeroizing<String>, Reason> {
        if !valid(name) {
            return Err(Reason::Invalid);
        }
        let path = self.0.join(name);
        let meta = std::fs::symlink_metadata(&path).map_err(|_| Reason::Denied)?;
        if !meta.is_file() || meta.len() > 4096 {
            return Err(Reason::Denied);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o077 != 0 {
                return Err(Reason::Denied);
            }
        }
        let text = std::fs::read_to_string(path).map_err(|_| Reason::Denied)?;
        let text = Zeroizing::new(text.trim().to_owned());
        if text.is_empty() {
            return Err(Reason::Denied);
        }
        Ok(text)
    }
}

#[derive(Default)]
pub struct MemorySecrets(Mutex<BTreeMap<String, String>>);
impl MemorySecrets {
    pub fn set(&self, name: &str, value: &str) -> Result<(), Reason> {
        if !valid(name) {
            return Err(Reason::Invalid);
        }
        self.0
            .lock()
            .map_err(|_| Reason::Unavailable)?
            .insert(name.to_owned(), value.to_owned());
        Ok(())
    }
}
impl Secrets for MemorySecrets {
    fn secret(&self, name: &str) -> Result<Zeroizing<String>, Reason> {
        self.0
            .lock()
            .map_err(|_| Reason::Unavailable)?
            .get(name)
            .cloned()
            .map(Zeroizing::new)
            .ok_or(Reason::Denied)
    }
}
