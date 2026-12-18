use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Platform {
    Linux,
    MacOs,
    Windows,
}

pub const MAC_LABEL: &str = "dev.orbist.login";

#[must_use]
pub fn current() -> Platform {
    orbist_trace::skip!("Pure compile-time platform lookup");
    if cfg!(windows) {
        Platform::Windows
    } else if cfg!(target_os = "macos") {
        Platform::MacOs
    } else {
        Platform::Linux
    }
}

#[must_use]
pub fn supported(platform: Platform) -> bool {
    orbist_trace::skip!("Pure platform capability lookup");
    platform != Platform::Windows
}

#[must_use]
pub fn entry(platform: Platform, home: &Path, config: Option<&Path>) -> Option<PathBuf> {
    orbist_trace::skip!("Pure path derivation for the login entry");
    match platform {
        Platform::Linux => Some(
            config
                .map_or_else(|| home.join(".config"), Path::to_path_buf)
                .join("autostart/orbist.desktop"),
        ),
        Platform::MacOs => Some(home.join(format!("Library/LaunchAgents/{MAC_LABEL}.plist"))),
        Platform::Windows => None,
    }
}

fn quoted(path: &Path) -> String {
    orbist_trace::skip!("Pure quoting of the executable path");
    let text = path
        .to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!("\"{text}\"")
}

fn escaped(path: &Path) -> String {
    orbist_trace::skip!("Pure XML escaping of the executable path");
    path.to_string_lossy()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[must_use]
pub fn contents(platform: Platform, executable: &Path) -> String {
    orbist_trace::skip!("Pure rendering of the login entry");
    match platform {
        Platform::MacOs => format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict>\
<key>Label</key><string>{MAC_LABEL}</string>\
<key>ProgramArguments</key><array><string>{}</string></array>\
<key>RunAtLoad</key><true/></dict></plist>\n",
            escaped(executable)
        ),
        _ => format!(
            "[Desktop Entry]\nType=Application\nName=Orbist\nExec={}\nTerminal=false\n\
X-GNOME-Autostart-enabled=true\n",
            quoted(executable)
        ),
    }
}

#[must_use]
pub fn registered(path: &Path) -> bool {
    orbist_trace::skip!("Read-only check for the login entry file");
    path.is_file()
}

pub fn set(path: &Path, platform: Platform, executable: &Path, on: bool) -> io::Result<()> {
    orbist_trace::event!("desktop.autostart", "on": on);
    if on {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        return fs::write(path, contents(platform, executable));
    }
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registering_and_removing_only_touch_the_given_directory() -> io::Result<()> {
        orbist_trace::skip!("Temporary login entry test");
        let temp = tempfile::tempdir()?;
        let path = entry(Platform::Linux, temp.path(), None)
            .ok_or_else(|| io::Error::other("missing Linux entry"))?;
        let exe = Path::new("/opt/or bist/orbist");
        set(&path, Platform::Linux, exe, true)?;
        assert!(registered(&path));
        let text = fs::read_to_string(&path)?;
        assert!(text.contains("Exec=\"/opt/or bist/orbist\""));
        set(&path, Platform::Linux, exe, false)?;
        set(&path, Platform::Linux, exe, false)?;
        assert!(!registered(&path));
        Ok(())
    }

    #[test]
    fn each_platform_has_its_own_entry() {
        orbist_trace::skip!("Platform path test");
        let home = Path::new("/h");
        assert_eq!(
            entry(Platform::Linux, home, Some(Path::new("/c"))),
            Some(PathBuf::from("/c/autostart/orbist.desktop"))
        );
        assert!(
            entry(Platform::MacOs, home, None)
                .is_some_and(|path| path.ends_with("dev.orbist.login.plist"))
        );
        assert!(entry(Platform::Windows, home, None).is_none());
        assert!(contents(Platform::MacOs, Path::new("/a&b")).contains("/a&amp;b"));
        assert!(!supported(Platform::Windows) && supported(Platform::Linux));
    }
}
