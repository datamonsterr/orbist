#![cfg(unix)]

use std::{
    collections::BTreeMap,
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
};

use orbist_engine::execution::{
    Harness, Installed, NativeLaunch, Programs, discover, native_launch, pi_launch,
};
use secrecy::SecretString;

type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

const POISON: &[(&str, &str)] = &[
    ("ANTHROPIC_API_KEY", "sk-ant-poison"),
    ("CLAUDE_CONFIG_DIR", "/poison/claude"),
    ("CLAUDE_CODE_USE_BEDROCK", "poison-bedrock"),
    ("CLAUDE_CODE_SHELL_PREFIX", "/poison/wrapper"),
    ("OPENAI_API_KEY", "sk-openai-poison"),
    ("CODEX_HOME", "/poison/codex"),
    ("CODEX_PROFILE", "poison"),
    ("GEMINI_API_KEY", "AIza-poison"),
    ("GOOGLE_APPLICATION_CREDENTIALS", "/poison/adc.json"),
    ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "poison-force"),
    ("PI_CODING_AGENT_DIR", "/poison/pi"),
    ("ORBIST_PI_API_KEY", "pi-poison"),
    ("XAI_API_KEY", "xai-poison"),
    ("AWS_ACCESS_KEY_ID", "AKIA-POISON"),
    ("UNEXPECTED_AMBIENT_SECRET", "ambient-secret"),
];

const SYS_HOME: &str = "/poison/system-home";
const SYS_XDG: &str = "/poison/system-xdg";

fn write_script(dir: &Path, name: &str, body: &str) -> Result<PathBuf> {
    let path = dir.join(name);
    let mut child = Command::new("/bin/sh")
        .args(["-c", r#"cat > "$1" && chmod 755 "$1""#, "sh"])
        .arg(&path)
        .stdin(Stdio::piped())
        .spawn()?;
    let written = child
        .stdin
        .take()
        .ok_or("missing script writer stdin")?
        .write_all(body.as_bytes());
    let status = child.wait()?;
    if !status.success() {
        return Err(format!("writing {} failed with {status}", path.display()).into());
    }
    written?;
    Ok(path)
}

fn dump_script(dir: &Path, name: &str) -> Result<PathBuf> {
    let checks = POISON
        .iter()
        .map(|(key, _)| format!("test -z \"${key}\" || exit 1"))
        .collect::<Vec<_>>()
        .join("\n");
    let script = format!(
        r#"#!/bin/sh
if [ "$1" = "--version" ]; then
    {checks}
    echo 1.0
    exit 0
fi
printf 'ARGS=%s\n' "$*"
/usr/bin/env
"#
    );
    write_script(dir, name, &script)
}

fn run_launch(
    launch: &NativeLaunch,
    programs: &Programs,
) -> Result<(String, BTreeMap<String, String>)> {
    let out = launch.command(programs)?.output()?;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let mut args = String::new();
    let mut vars = BTreeMap::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if let Some(rest) = line.strip_prefix("ARGS=") {
            rest.clone_into(&mut args);
        } else if let Some((k, v)) = line.split_once('=') {
            vars.insert(k.to_owned(), v.to_owned());
        }
    }
    Ok((args, vars))
}

fn reexec(test_name: &str) -> Result {
    let mut cmd = Command::new(env::current_exe()?);
    cmd.args(["--exact", test_name, "--nocapture"])
        .env("ORBIST_POISON_CHILD", "1")
        .env("HOME", SYS_HOME)
        .env("XDG_CONFIG_HOME", SYS_XDG)
        .env("XDG_DATA_HOME", SYS_XDG)
        .env("XDG_STATE_HOME", SYS_XDG)
        .env("XDG_CACHE_HOME", SYS_XDG);
    for &(k, v) in POISON {
        cmd.env(k, v);
    }
    let out = cmd.output()?;
    assert!(
        out.status.success(),
        "{test_name} failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    Ok(())
}

fn assert_clean(vars: &BTreeMap<String, String>, allowed: &[&str]) {
    for &(k, poison) in POISON {
        if allowed.contains(&k) {
            assert_ne!(vars.get(k).map(String::as_str), Some(poison));
        } else {
            assert!(!vars.contains_key(k), "leaked {k}");
        }
    }
}

fn assert_isolated_home(vars: &BTreeMap<String, String>, root: &Path) {
    assert_eq!(
        vars.get("HOME").map(PathBuf::from),
        Some(root.to_path_buf())
    );
    assert_eq!(
        vars.get("XDG_CONFIG_HOME").map(PathBuf::from),
        Some(root.join(".config"))
    );
    assert_eq!(
        vars.get("XDG_DATA_HOME").map(PathBuf::from),
        Some(root.join(".local/share"))
    );
    assert_eq!(
        vars.get("XDG_STATE_HOME").map(PathBuf::from),
        Some(root.join(".local/state"))
    );
    assert_eq!(
        vars.get("XDG_CACHE_HOME").map(PathBuf::from),
        Some(root.join(".cache"))
    );
}

#[test]
fn managed_and_system_isolation_under_poisoned_env() -> Result {
    if env::var_os("ORBIST_POISON_CHILD").is_none() {
        return reexec("managed_and_system_isolation_under_poisoned_env");
    }

    let temp = tempfile::tempdir()?;
    let bin = temp.path().join("bin");
    fs::create_dir_all(&bin)?;
    for name in ["codex", "claude", "agy", "pi"] {
        dump_script(&bin, name)?;
    }
    let programs = Programs::confined(&bin, temp.path());

    for (harness, key) in [
        (Harness::Codex, "CODEX_HOME"),
        (Harness::Claude, "CLAUDE_CONFIG_DIR"),
        (Harness::Antigravity, "AGY_CLI_FORCE_FILE_TOKEN_STORAGE"),
    ] {
        let root = temp.path().join(format!("system-project-{key}"));
        let launch = native_launch(harness, &root).ok_or("missing launch")?;
        assert!(launch.is_managed());
        let (args, vars) = run_launch(&launch, &programs)?;
        assert_isolated_home(&vars, &root);
        assert_clean(&vars, &[key]);
        if harness == Harness::Antigravity {
            assert_eq!(
                args,
                format!(
                    "acp --gemini_dir {} --dangerously-skip-permissions",
                    root.join(".gemini").display()
                )
            );
            assert_eq!(vars.get(key).map(String::as_str), Some("1"));
        } else {
            assert_eq!(vars.get(key).map(PathBuf::from), Some(root));
        }
        assert_eq!(vars.get("PATH").map(PathBuf::from), Some(bin.clone()));
    }

    let pi_root = temp.path().join("managed-pi");
    let pi = pi_launch("Grok", &pi_root, Some(SecretString::from("xai-managed")));
    assert!(pi.is_managed());
    let (args, vars) = run_launch(&pi, &programs)?;
    assert_eq!(args, "--mode rpc --provider xai");
    assert_isolated_home(&vars, &pi_root);
    assert_clean(&vars, &["PI_CODING_AGENT_DIR", "XAI_API_KEY"]);
    assert_eq!(
        vars.get("XAI_API_KEY").map(String::as_str),
        Some("xai-managed")
    );

    for harness in [Harness::Codex, Harness::Claude] {
        let launch = NativeLaunch::system(harness).ok_or("system ctor")?;
        assert!(!launch.is_managed());
        let (_, vars) = run_launch(&launch, &programs)?;
        assert_eq!(vars.get("HOME").map(String::as_str), Some(SYS_HOME));
        assert_eq!(
            vars.get("XDG_CONFIG_HOME").map(String::as_str),
            Some(SYS_XDG)
        );
        assert_clean(&vars, &[]);
    }

    assert!(NativeLaunch::system(Harness::Antigravity).is_none());
    let mut cleared_agy =
        native_launch(Harness::Antigravity, &temp.path().join("agy-x")).ok_or("agy")?;
    cleared_agy.environment.clear();
    assert!(cleared_agy.command(&programs).is_err());

    let found = discover(&programs);
    assert_eq!(found.len(), 4);
    for installed in &found {
        for &(k, v) in POISON {
            assert!(
                !installed.version.contains(&format!("{k}=")),
                "probe leaked {k}"
            );
            assert!(!installed.version.contains(v), "probe leaked {v}");
        }
    }
    Ok(())
}

#[test]
fn concurrent_managed_launches_do_not_bleed() -> Result {
    let temp = tempfile::tempdir()?;
    let bin = temp.path().join("bin");
    fs::create_dir_all(&bin)?;
    for name in ["codex", "claude", "agy", "pi"] {
        dump_script(&bin, name)?;
    }
    let programs = Programs::confined(&bin, temp.path());

    let handles: Vec<_> = (0..8)
        .map(|idx| {
            let programs = programs.clone();
            let root = temp.path().join(format!("acct-{idx}"));
            thread::spawn(move || -> Result {
                fs::create_dir_all(&root)?;
                let (launch, expected_secret) = match idx % 4 {
                    0 => (native_launch(Harness::Codex, &root).ok_or("codex")?, None),
                    1 => (native_launch(Harness::Claude, &root).ok_or("claude")?, None),
                    2 => (
                        native_launch(Harness::Antigravity, &root).ok_or("agy")?,
                        None,
                    ),
                    _ => {
                        let tok = format!("tok-{idx}");
                        (
                            pi_launch("Grok", &root, Some(SecretString::from(tok.clone()))),
                            Some(tok),
                        )
                    }
                };
                let (args, vars) = run_launch(&launch, &programs)?;
                assert_isolated_home(&vars, &root);
                if idx % 4 == 2 {
                    assert!(
                        args.contains(&format!("--gemini_dir {}", root.join(".gemini").display()))
                    );
                    assert_eq!(
                        vars.get("AGY_CLI_FORCE_FILE_TOKEN_STORAGE")
                            .map(String::as_str),
                        Some("1")
                    );
                }
                if let Some(tok) = expected_secret {
                    assert_eq!(vars.get("XAI_API_KEY"), Some(&tok));
                }
                Ok(())
            })
        })
        .collect();

    for handle in handles {
        handle.join().map_err(|_| "thread failed")??;
    }
    Ok(())
}

#[test]
fn confined_path_shims_and_probe_bounds() -> Result {
    let temp = tempfile::tempdir()?;
    let bin = temp.path().join("bin");
    let root = temp.path().join("acct");
    fs::create_dir_all(&bin)?;
    fs::create_dir_all(&root)?;

    write_script(
        &bin,
        "helper",
        "#!/bin/sh\nprintf 'SHIM:%s:%s\\n' \"$HOME\" \"$PATH\"\n",
    )?;
    write_script(
        &bin,
        "codex",
        "#!/bin/sh\n[ \"$1\" = --version ] && echo 'codex 2.0' && exit 0\nexec helper\n",
    )?;
    write_script(&bin, "claude", "#!/bin/sh\nprintf '   \\n'\n")?;
    write_script(
        &bin,
        "agy",
        "#!/bin/sh\n/usr/bin/head -c 4097 /dev/zero | /usr/bin/tr '\\0' 'x'\n",
    )?;

    write_script(&bin, "pi", "#!/bin/sh\nprintf 'pi 1.0\\377\\n'\n")?;
    let programs = Programs::confined(&bin, temp.path());
    assert_eq!(programs.resolve("../codex"), None);
    assert_eq!(programs.resolve("/bin/sh"), None);
    assert_eq!(programs.resolve(""), None);
    assert_eq!(programs.launch_path(), Some(bin.as_os_str().to_owned()));

    let found = discover(&programs);
    assert!(
        found
            .iter()
            .any(|d| d.harness == Harness::Codex && d.version == "codex 2.0")
    );
    assert!(!found.iter().any(|d| d.harness == Harness::Claude));
    assert!(!found.iter().any(|d| d.harness == Harness::Antigravity));
    assert!(!found.iter().any(|d| d.harness == Harness::Pi));

    let launch = native_launch(Harness::Codex, &root).ok_or("codex")?;
    let out = launch.command(&programs)?.output()?;
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        format!("SHIM:{}:{}", root.display(), bin.display())
    );
    Ok(())
}

#[test]
fn probe_closes_inherited_stdout_on_leader_exit() -> Result {
    let temp = tempfile::tempdir()?;
    write_script(
        temp.path(),
        "codex",
        "#!/bin/sh\n/bin/sleep 10 &\necho codex\n",
    )?;
    let programs = Programs::confined(temp.path(), temp.path());
    let start = std::time::Instant::now();
    let found = discover(&programs);
    assert_eq!(
        found,
        vec![Installed {
            harness: Harness::Codex,
            version: "codex".into(),
        }],
        "direct codex --version: {:?}",
        Command::new(temp.path().join("codex"))
            .arg("--version")
            .stdout(Stdio::null())
            .status()
    );
    assert!(start.elapsed().as_secs() < 3);
    write_script(temp.path(), "codex", "#!/bin/sh\nprintf 'codex 1.'\n")?;
    assert_eq!(discover(&programs), Vec::new());
    Ok(())
}

#[test]
fn stderr_probe_is_bounded_and_requires_complete_versions() -> Result {
    for body in [
        "echo warning >&2",
        "echo 'warning: upgrade to 1.2.3' >&2",
        "printf 1.2.3 >&2",
        "echo 1.2.3 >&2; printf '%05000d' 0 >&2",
    ] {
        let temp = tempfile::tempdir()?;
        write_script(temp.path(), "pi", &format!("#!/bin/sh\n{body}\n"))?;
        assert_eq!(
            discover(&Programs::confined(temp.path(), temp.path())),
            Vec::new()
        );
    }
    let temp = tempfile::tempdir()?;
    write_script(
        temp.path(),
        "pi",
        "#!/bin/sh\n/bin/sleep 10 &\necho 0.73.1 >&2\n",
    )?;
    let start = std::time::Instant::now();
    let found = discover(&Programs::confined(temp.path(), temp.path()));
    assert_eq!(found[0].version, "0.73.1");
    assert!(start.elapsed().as_secs() < 3);
    Ok(())
}
