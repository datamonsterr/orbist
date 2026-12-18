use anyhow::{Context as _, ensure};
use clap::Parser;
use orbist_engine::execution::{Keyring, Platform, ReleaseHost, Vault, service_unit};
use std::{
    env,
    ffi::OsString,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Command, ExitCode},
};

pub fn data_dir() -> anyhow::Result<PathBuf> {
    orbist_trace::skip!("Desktop data paths may disclose user names");
    if let Some(chosen) = std::env::var_os("ORBIST_DATA_DIR") {
        return Ok(chosen.into());
    }
    let home = || {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .context("HOME is not set")
    };
    Ok(if cfg!(target_os = "macos") {
        home()?.join("Library/Application Support/Orbist")
    } else if cfg!(windows) {
        PathBuf::from(std::env::var_os("APPDATA").context("APPDATA is not set")?).join("Orbist")
    } else {
        match std::env::var_os("XDG_DATA_HOME") {
            Some(data) => PathBuf::from(data).join("orbist"),
            None => home()?.join(".local/share/orbist"),
        }
    })
}

#[derive(serde::Deserialize)]
struct Layout<'a> {
    #[serde(borrow)]
    linux: Linux<'a>,
    #[serde(borrow)]
    macos: Mac<'a>,
}

#[derive(serde::Deserialize)]
struct Linux<'a> {
    binary: &'a str,
    desktop: &'a str,
    icon: &'a str,
}

#[derive(serde::Deserialize)]
struct Mac<'a> {
    bundle: &'a str,
    executable: &'a str,
}

fn layout() -> anyhow::Result<Layout<'static>> {
    orbist_trace::skip!("Read the immutable packaging manifest");
    Ok(serde_json::from_str(include_str!(
        "../../../packaging/install-layout.json"
    ))?)
}

#[derive(Default)]
struct Plan {
    states: Vec<PathBuf>,
    directories: Vec<PathBuf>,
    files: Vec<PathBuf>,
    accounts: Vec<String>,
    unit: Option<(Platform, PathBuf)>,
    task: bool,
    package: Option<&'static str>,
    uninstaller: Option<PathBuf>,
}

impl Plan {
    fn discover(uninstall: bool) -> anyhow::Result<Self> {
        orbist_trace::skip!("Removal inventory contains private paths and account identifiers");
        let home = env::home_dir().context("missing home directory")?;
        let platform = if cfg!(windows) {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Linux
        };
        let data = data_dir()?;
        if env::var_os("ORBIST_DATA_DIR").is_some() && data.try_exists()? {
            ensure!(
                data.join("desktop.redb").is_file() || data.join("orbist.redb").is_file(),
                "Unrecognized ORBIST_DATA_DIR"
            );
        }
        let config =
            env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), PathBuf::from);
        let mut plan = Self {
            states: vec![
                data,
                crate::state::locate(None, "coordinator")?,
                crate::state::locate(None, "worker")?,
            ],
            directories: vec![
                orbist_trace::default_directory(&home),
                orbist_fleet::checkpoint::checkout::default_directory(&home),
            ],
            ..Self::default()
        };
        let unit = service_unit(platform, "", &[]);
        match platform {
            Platform::Linux => {
                plan.unit = Some((platform, config.join("systemd/user").join(unit.file)));
                let desktop = Path::new(layout()?.linux.desktop);
                plan.files.push(
                    config
                        .join("autostart")
                        .join(desktop.file_name().context("missing desktop entry")?),
                );
            }
            Platform::MacOs => {
                plan.unit = Some((platform, home.join("Library/LaunchAgents").join(unit.file)));
            }
            Platform::Windows => {
                plan.task = Command::new("schtasks")
                    .args(["/Query", "/TN", "Orbist"])
                    .output()?
                    .status
                    .success();
            }
        }
        if let Some((_, path)) = &plan.unit {
            if path.try_exists()? {
                plan.files.push(path.clone());
            } else {
                plan.unit = None;
            }
        }
        if uninstall {
            let program = env::current_exe()?;
            let share = env::var_os("XDG_DATA_HOME")
                .map_or_else(|| home.join(".local/share"), PathBuf::from);
            plan.installation(
                platform,
                &program,
                &share,
                ReleaseHost::packaged(&program),
                registered_uninstaller,
            )?;
        }
        plan.files
            .retain(|path| path.is_file() || path.is_symlink());
        plan.states.retain(|path| path.is_dir());
        plan.directories.retain(|path| path.is_dir());
        plan.validate(&home)?;
        Ok(plan)
    }

    fn credentials(&mut self) -> anyhow::Result<()> {
        orbist_trace::skip!("Do not record the local credential inventory");
        match Keyring::accounts() {
            Ok(names) => self.accounts = names,
            Err(error) if error.0 == "no secret service" => {
                orbist_trace::err!(
                    "Secret Service unavailable. Check the orbist keyring manually."
                );
            }
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    fn installation(
        &mut self,
        platform: Platform,
        program: &Path,
        share: &Path,
        packaged: bool,
        registry: impl FnOnce(&Path) -> anyhow::Result<Option<PathBuf>>,
    ) -> anyhow::Result<()> {
        orbist_trace::skip!("Resolve installer ownership without recording executable paths");
        let layout = layout()?;
        let bundle = Path::new(layout.macos.bundle).join(layout.macos.executable);
        let brew = program
            .components()
            .any(|part| part.as_os_str() == "Cellar");
        if packaged || brew {
            self.package = Some(if platform == Platform::MacOs || brew {
                "brew uninstall orbist"
            } else if platform == Platform::Windows {
                "winget uninstall Orbist"
            } else {
                "sudo apt remove orbist"
            });
            return Ok(());
        }
        match platform {
            Platform::Linux => {
                self.files.push(share.join(layout.linux.desktop));
                self.files.push(share.join(layout.linux.icon));
                if let Some(image) = env::var_os("APPIMAGE").map(PathBuf::from)
                    && let Some(mount) = env::var_os("APPDIR")
                    && program.starts_with(PathBuf::from(mount))
                    && image
                        .extension()
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("AppImage"))
                    && image.file_stem().is_some_and(|name| {
                        name.to_string_lossy()
                            .to_ascii_lowercase()
                            .starts_with("orbist")
                    })
                {
                    self.files.push(image);
                    return Ok(());
                }
            }
            Platform::MacOs if program.ends_with(&bundle) => {
                self.directories.push(
                    program
                        .ancestors()
                        .nth(bundle.components().count() - 1)
                        .context("invalid app bundle")?
                        .to_owned(),
                );
                return Ok(());
            }
            Platform::Windows => {
                self.uninstaller = registry(program)?;
                if self.uninstaller.is_some() {
                    return Ok(());
                }
            }
            Platform::MacOs => {}
        }
        if program.ends_with(layout.linux.binary) || program.ends_with("bin/orbist.exe") {
            self.files.push(program.to_owned());
        } else {
            orbist_trace::err!("Unrecognized installation. Keeping {}", program.display());
        }
        Ok(())
    }

    fn validate(&self, home: &Path) -> anyhow::Result<()> {
        orbist_trace::skip!("Validate user paths without logging their contents");
        for path in self
            .states
            .iter()
            .chain(&self.directories)
            .chain(&self.files)
        {
            ensure!(
                path.is_absolute()
                    && !path
                        .components()
                        .any(|part| part == std::path::Component::ParentDir)
                    && !path.is_symlink()
                    && !home.starts_with(path),
                "Unsafe removal path {}",
                path.display()
            );
            for parent in path.ancestors() {
                ensure!(
                    !parent.is_symlink()
                        && !parent.join(".git").exists()
                        && ![".git", ".codex", ".claude", ".gemini"]
                            .iter()
                            .any(|name| parent.ends_with(name)),
                    "Protected path {}",
                    parent.display()
                );
            }
        }
        let binary = env::current_exe()?;
        for dir in self.states.iter().chain(&self.directories) {
            ensure!(
                !binary.starts_with(dir) || dir.extension().is_some_and(|ext| ext == "app"),
                "Executable inside data directory {}",
                dir.display()
            );
            guard_tree(dir)?;
        }
        Ok(())
    }

    fn list(&self, out: &mut impl Write) -> io::Result<()> {
        orbist_trace::skip!("Print only to local operator, never to traces");
        writeln!(out, "Stop local Orbist service and remove:")?;
        for path in self
            .states
            .iter()
            .chain(&self.directories)
            .chain(&self.files)
        {
            writeln!(out, "  {}", path.display())?;
        }
        for account in &self.accounts {
            writeln!(
                out,
                "  keyring orbist / {}",
                serde_json::to_string(account)?
            )?;
        }
        if self.task {
            writeln!(out, "  Scheduled task Orbist")?;
        }
        if let Some(program) = &self.uninstaller {
            writeln!(
                out,
                "  {} and Start menu shortcut via {}",
                program.with_file_name("orbist.exe").display(),
                program.display()
            )?;
        }
        if let Some(command) = self.package {
            writeln!(out, "Remove package separately: {command}")?;
        }
        Ok(())
    }

    fn execute(
        &self,
        options: &Options,
        out: &mut impl Write,
        mut input: impl io::BufRead,
        remove: impl FnMut(&str) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        orbist_trace::skip!("Never trace confirmation input or removal inventories");
        self.list(out)?;
        if options.dry_run {
            return Ok(());
        }
        if !options.yes {
            write!(out, "Continue? [y/N] ")?;
            out.flush()?;
            let mut answer = String::new();
            input.read_line(&mut answer)?;
            if !matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes") {
                return Ok(());
            }
        }
        self.validate(&env::home_dir().context("missing home directory")?)?;
        self.apply(remove)
    }

    #[allow(clippy::zombie_processes)]
    fn apply(&self, mut remove: impl FnMut(&str) -> anyhow::Result<()>) -> anyhow::Result<()> {
        orbist_trace::skip!("Removal must not recreate the trace directory");
        if let Some((platform, path)) = &self.unit {
            let status = if *platform == Platform::Linux {
                Command::new("systemctl")
                    .args(["--user", "disable", "--now"])
                    .arg(path.file_name().context("missing unit name")?)
                    .status()?
            } else {
                Command::new("launchctl").arg("unload").arg(path).status()?
            };
            ensure!(status.success(), "Could not stop {}", path.display());
        }
        if self.task {
            let status = Command::new("schtasks")
                .args(["/End", "/TN", "Orbist"])
                .status()?;
            ensure!(status.success(), "Could not stop Orbist task");
            ensure!(
                Command::new("schtasks")
                    .args(["/Delete", "/TN", "Orbist", "/F"])
                    .status()?
                    .success(),
                "Could not delete Orbist task"
            );
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        for path in &self.states {
            runtime.block_on(crate::local::stop(path))?;
        }
        for name in &self.accounts {
            remove(name)?;
        }
        for dir in self.states.iter().chain(&self.directories) {
            fs::remove_dir_all(dir).with_context(|| format!("Remove {}", dir.display()))?;
        }
        for path in &self.files {
            if cfg!(windows) && *path == env::current_exe()? {
                Command::new("powershell.exe")
                    .args(["-NoProfile","-Command",
                    "Wait-Process -Id $env:ORBIST_PID -ErrorAction SilentlyContinue; Remove-Item -LiteralPath $env:ORBIST_BINARY"])
                    .env("ORBIST_PID",std::process::id().to_string())
                    .env("ORBIST_BINARY",path)
                    .spawn()?;
            } else {
                fs::remove_file(path).with_context(|| format!("Remove {}", path.display()))?;
            }
        }
        if let Some(program) = &self.uninstaller {
            Command::new(program).spawn()?;
        }
        Ok(())
    }
}

fn guard_tree(path: &Path) -> anyhow::Result<()> {
    orbist_trace::skip!("Avoid tracing project and provider paths");
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        ensure!(
            ![".git", ".codex", ".claude", ".gemini"]
                .iter()
                .any(|name| entry.file_name() == *name),
            "Protected content in {}",
            path.display()
        );
        if entry.file_type()?.is_dir() {
            guard_tree(&entry.path())?;
        }
    }
    Ok(())
}

fn registered_uninstaller(program: &Path) -> anyhow::Result<Option<PathBuf>> {
    orbist_trace::skip!("Windows registry values contain private user paths");
    let identity: serde_json::Value =
        serde_json::from_str(include_str!("../../../packaging/release-identity.json"))?;
    let result = Command::new("powershell.exe")
        .args(["-NoProfile", "-Command", r"[Console]::OutputEncoding=[Text.Encoding]::UTF8
        $key = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\' + $env:ORBIST_APP_ID + '_is1'
        if (Test-Path -LiteralPath $key) { (Get-ItemProperty -LiteralPath $key -ErrorAction Stop).UninstallString }"])
        .env("ORBIST_APP_ID", identity["desktop"].as_str().context("missing application ID")?)
        .output()?;
    ensure!(
        result.status.success(),
        "Cannot inspect the registered uninstaller"
    );
    let value = String::from_utf8(result.stdout)?;
    let path = PathBuf::from(value.trim().trim_matches('"'));
    if !path.is_absolute() || !path.is_file() {
        return Ok(None);
    }
    let path = path.canonicalize()?;
    let executable = program.canonicalize()?;
    Ok((path.parent() == executable.parent() && path != executable).then_some(path))
}

#[derive(clap::Parser)]
struct Options {
    #[arg(long, help = "Only list what would be removed")]
    dry_run: bool,
    #[arg(long, help = "Skip confirmation")]
    yes: bool,
}

pub(crate) fn run(uninstall: bool, args: &[OsString]) -> ExitCode {
    orbist_trace::skip!("Standalone local removal never starts a trace");
    let name = if uninstall { "uninstall" } else { "clean" };
    let options =
        Options::parse_from(std::iter::once(OsString::from(name)).chain(args.iter().cloned()));
    let result = Plan::discover(uninstall).and_then(|mut plan| {
        plan.credentials()?;
        plan.execute(&options, &mut io::stdout(), io::stdin().lock(), |name| {
            Ok(Keyring.remove(name)?)
        })
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            orbist_trace::err!("Cannot {name}: {error:#}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn isolated_clean() -> anyhow::Result<()> {
        if env::var_os("ORBIST_TEST_TEMP_HOME").is_none() {
            let temp = tempfile::tempdir()?;
            let status = Command::new(env::current_exe()?)
                .args(["--exact", "removal::tests::isolated_clean"])
                .env_clear()
                .env("HOME", temp.path())
                .env("TMPDIR", env::temp_dir())
                .env("ORBIST_TEST_TEMP_HOME", temp.path())
                .status()?;
            ensure!(status.success());
            return Ok(());
        }
        let home = PathBuf::from(env::var_os("ORBIST_TEST_TEMP_HOME").context("temp home")?);
        ensure!(env::home_dir().as_ref() == Some(&home));
        let owned = [
            ".local/share/orbist/desktop.redb",
            ".local/state/orbist/coordinator/orbist.redb",
            ".orbist/traces/a",
            ".orbist/checkout-leases/a.lease",
            ".config/autostart/orbist.desktop",
        ];
        let kept = [
            ".codex/login",
            ".claude/login",
            ".gemini/login",
            "project/.git/config",
            "project/source",
            ".orbist/other",
            ".local/bin/orbist",
        ];
        ensure!(home.starts_with(env::temp_dir()) && fs::read_dir(&home)?.next().is_none());
        for item in owned.iter().chain(&kept) {
            let path = home.join(item);
            fs::create_dir_all(path.parent().context("parent")?)?;
            fs::write(path, "keep")?;
        }
        std::os::unix::fs::symlink(home.join("project"), data_dir()?.join("linked"))?;
        let mut plan = Plan::discover(false)?;
        let mut fake = vec!["orbist-user", "other-service"];
        plan.accounts = vec![fake[0].to_owned()];
        let mut listing = Vec::new();
        for args in [vec!["clean", "--yes", "--dry-run"], vec!["clean"]] {
            listing.clear();
            plan.execute(
                &Options::try_parse_from(args)?,
                &mut listing,
                &b"n\n"[..],
                |_| anyhow::bail!("unexpected deletion"),
            )?;
            assert!(owned.iter().all(|name| home.join(name).is_file()));
            let lines = std::str::from_utf8(&listing)?;
            for item in owned {
                let path = home.join(item);
                let target = if path.extension().is_some_and(|ext| ext == "desktop") {
                    path.as_path()
                } else {
                    path.parent().context("parent")?
                };
                assert!(
                    lines
                        .lines()
                        .any(|line| line.trim() == target.to_string_lossy())
                );
            }
        }
        let output = String::from_utf8(listing)?;
        assert!(output.contains("keyring orbist / \"orbist-user\""));
        assert!(!output.contains("other-service"));
        assert!(!output.contains("bin/orbist"));
        plan.execute(
            &Options::try_parse_from(["clean", "--yes"])?,
            &mut Vec::new(),
            io::empty(),
            |name| {
                fake.retain(|user| *user != name);
                Ok(())
            },
        )?;
        assert_eq!(fake, ["other-service"]);
        assert!(owned.iter().all(|name| !home.join(name).exists()));
        assert!(kept.iter().all(|name| home.join(name).is_file()));
        Ok(())
    }

    #[test]
    fn protected_trees_are_refused() -> anyhow::Result<()> {
        let temp = tempfile::tempdir()?;
        for name in ["project/.git", ".codex", ".claude", ".gemini"] {
            let dir = temp.path().join("state");
            fs::create_dir_all(dir.join(name))?;
            assert!(guard_tree(&dir).is_err());
            fs::remove_dir_all(dir)?;
        }
        Ok(())
    }

    #[test]
    fn installation_inventory() -> anyhow::Result<()> {
        for (platform, program, expected) in [
            (
                Platform::Linux,
                "/home/me/.local/bin/orbist",
                vec![
                    "bin/orbist",
                    "applications/orbist.desktop",
                    "icons/hicolor/scalable/apps/orbist.svg",
                ],
            ),
            (
                Platform::MacOs,
                "/Applications/Orbist.app/Contents/MacOS/orbist",
                vec!["/Applications/Orbist.app"],
            ),
            (
                Platform::Windows,
                "Programs/Orbist/orbist.exe",
                vec!["orbist.exe", "Start menu", "unins000.exe"],
            ),
            (
                Platform::Linux,
                "/usr/bin/orbist",
                vec!["sudo apt remove orbist"],
            ),
        ] {
            let mut plan = Plan::default();
            plan.installation(
                platform,
                Path::new(program),
                Path::new("/home/me/.local/share"),
                program.starts_with("/usr"),
                |exe| Ok(Some(exe.with_file_name("unins000.exe"))),
            )?;
            let mut output = Vec::new();
            plan.execute(
                &Options::try_parse_from(["uninstall", "--dry-run"])?,
                &mut output,
                io::empty(),
                |_| anyhow::bail!("dry run"),
            )?;
            let text = String::from_utf8(output)?.replace('\\', "/");
            for needle in expected {
                assert!(text.contains(needle), "{text}");
            }
            if program.starts_with("/usr") {
                assert_eq!(plan.files, Vec::<PathBuf>::new());
            }
        }
        Ok(())
    }
}
