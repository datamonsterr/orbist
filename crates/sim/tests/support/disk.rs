use std::{fs, io, path::PathBuf};
pub struct Disk(PathBuf);
impl Disk {
    pub fn new(label: &str) -> io::Result<Self> {
        let path = std::env::temp_dir().join(format!("orbist-{label}-{}", std::process::id()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
    pub fn store(&self) -> PathBuf {
        self.0.join("home.redb")
    }
}
impl Drop for Disk {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}
