use std::{
    collections::HashSet,
    env,
    ffi::{OsStr, OsString},
    fs,
    path::{Component, Path, PathBuf},
    sync::{Arc, Mutex},
};

const APPS: [&str; 2] = ["orbist", "orbist-headless"];

#[derive(Debug, Clone)]
pub struct Programs {
    search_path: OsString,
    root: Option<PathBuf>,
    log: Option<Arc<Mutex<Vec<String>>>>,
}

impl Programs {
    #[must_use]
    pub fn installed() -> Self {
        let app = env::current_exe()
            .ok()
            .and_then(|binary| binary.file_stem().map(OsStr::to_owned))
            .is_some_and(|stem| APPS.iter().any(|app| stem == *app));
        if app {
            Self {
                search_path: env::var_os("PATH").unwrap_or_default(),
                root: None,
                log: None,
            }
        } else {
            Self::none()
        }
    }

    #[must_use]
    pub fn none() -> Self {
        Self {
            search_path: OsString::new(),
            root: None,
            log: None,
        }
    }

    #[must_use]
    #[allow(clippy::missing_panics_doc)]
    pub fn confined(search_path: impl Into<OsString>, root: &Path) -> Self {
        let root = real(root);
        let temporary = real(&env::temp_dir());
        assert!(
            root != temporary && root.starts_with(&temporary),
            "a test folder must be inside the temporary folder"
        );
        Self {
            search_path: search_path.into(),
            root: Some(root),
            log: None,
        }
    }

    #[must_use]
    pub fn recording(mut self) -> Self {
        self.log = Some(Arc::default());
        self
    }

    #[must_use]
    pub fn recorded(&self) -> Vec<String> {
        self.log
            .as_ref()
            .and_then(|log| log.lock().ok().map(|names| names.clone()))
            .unwrap_or_default()
    }

    #[must_use]
    pub fn search_path(&self) -> &OsStr {
        &self.search_path
    }

    #[must_use]
    pub fn launch_path(&self) -> Option<OsString> {
        let mut seen = HashSet::new();
        let mut directories = Vec::new();
        for directory in env::split_paths(&self.search_path) {
            if directory.is_absolute() && seen.insert(directory.clone()) {
                directories.push(directory);
            }
        }
        (!directories.is_empty())
            .then(|| env::join_paths(directories).ok())
            .flatten()
    }

    #[must_use]
    #[allow(clippy::missing_panics_doc)]
    pub fn resolve(&self, name: &str) -> Option<PathBuf> {
        orbist_trace::skip!("Frequent PATH lookup covered by harness discovery and launch");
        if let Some(log) = &self.log
            && let Ok(mut names) = log.lock()
        {
            names.push(name.to_owned());
        }
        let mut components = Path::new(name).components();
        if !matches!(
            (components.next(), components.next()),
            (Some(Component::Normal(_)), None)
        ) {
            return None;
        }
        #[cfg(windows)]
        let files = windows_extensions(env::var("PATHEXT").as_deref().ok())
            .into_iter()
            .map(|suffix| format!("{name}{suffix}"))
            .collect::<Vec<_>>();
        #[cfg(not(windows))]
        let files = [format!("{name}{}", env::consts::EXE_SUFFIX)];
        let path = env::split_paths(&self.search_path)
            .filter(|directory| directory.is_absolute())
            .flat_map(|directory| files.iter().map(move |file| directory.join(file)))
            .find(|path| runnable(path))?;
        if let Some(root) = &self.root {
            assert!(
                real(&path).starts_with(root),
                "{} resolves outside the test folder",
                path.display()
            );
        }
        Some(path)
    }
}

fn real(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

#[cfg(unix)]
fn runnable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|found| found.is_file() && found.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn runnable(path: &Path) -> bool {
    path.is_file()
}

#[cfg(any(windows, test))]
fn windows_extensions(pathext: Option<&str>) -> Vec<&str> {
    orbist_trace::skip!("Pure PATHEXT parsing for program lookup");
    let extensions = pathext
        .unwrap_or_default()
        .split(';')
        .map(str::trim)
        .filter(|suffix| {
            suffix.strip_prefix('.').is_some_and(|ext| {
                !ext.is_empty()
                    && ext
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            })
        })
        .collect::<Vec<_>>();
    if extensions.is_empty() {
        vec![".COM", ".EXE", ".BAT", ".CMD"]
    } else {
        extensions
    }
}

#[cfg(test)]
mod tests {
    use super::windows_extensions;

    #[test]
    fn preserves_pathext_order_and_skips_unsafe_suffixes() {
        assert_eq!(
            windows_extensions(Some(
                " .cmd ;.a/b;.a\\b;.;.a:b;exe;.EXE;.foo.bar;.PS1;.my-tool_1;.bat"
            )),
            [".cmd", ".EXE", ".PS1", ".my-tool_1", ".bat"]
        );
    }

    #[test]
    fn defaults_when_pathext_has_no_valid_extensions() {
        for value in [None, Some(""), Some(";;..;.*/;")] {
            assert_eq!(windows_extensions(value), [".COM", ".EXE", ".BAT", ".CMD"]);
        }
    }

    #[cfg(windows)]
    #[test]
    fn resolves_cmd_before_later_exe() -> Result<(), Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let later = root.path().join("later");
        std::fs::create_dir(&later)?;
        std::fs::write(root.path().join("tool.cmd"), "")?;
        std::fs::write(later.join("tool.exe"), "")?;
        let path = std::env::join_paths([root.path(), later.as_path()])?;
        let programs = super::Programs::confined(path, root.path());
        let resolved = programs.resolve("tool").ok_or("tool.cmd missing")?;
        assert_eq!(
            std::fs::canonicalize(resolved)?,
            std::fs::canonicalize(root.path().join("tool.cmd"))?
        );
        Ok(())
    }
}
