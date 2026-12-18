use orbist_engine::setup::{ensure_inside_workspace, home::Files};
use serde_json::Value;
use std::{fs, path::Path, process::Command, thread, time::Duration};

#[cfg(test)]
const ENTRY: &str = ".orbist/config.toml";

fn command(root: &Path, program: &str, args: &[&str]) -> Result<String, String> {
    orbist_trace::skip!(
        "Git and GitHub arguments and output can include private repository details"
    );
    let output = Command::new(program)
        .args(args)
        .current_dir(root)
        .env("GIT_ALLOW_PROTOCOL", "https:ssh:file")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!("{program} {} failed ({})", args[0], output.status));
    }
    String::from_utf8(output.stdout)
        .map(|s| s.trim().to_owned())
        .map_err(|e| e.to_string())
}

fn checkout(repo: &Path, url: &str) -> Result<tempfile::TempDir, String> {
    orbist_trace::skip!("Disposable checkout of the approved main branch");
    let temp = tempfile::tempdir().map_err(|e| e.to_string())?;
    command(
        repo,
        "git",
        &[
            "clone",
            "--no-local",
            "--quiet",
            "--single-branch",
            "--branch",
            "main",
            "--depth",
            "1",
            "--",
            url,
            temp.path().to_str().ok_or("invalid temporary path")?,
        ],
    )?;
    Ok(temp)
}

pub(super) fn follow(
    repo: &Path,
    once: bool,
    apply: impl Fn(&Path) -> Result<Value, String>,
) -> Result<Value, String> {
    orbist_trace::event!("config.follow");
    let url = if command(repo, "git", &["remote"])?
        .lines()
        .any(|line| line == "origin")
    {
        command(repo, "git", &["remote", "get-url", "origin"])?
    } else {
        ".".to_owned()
    };
    let mut current: Option<tempfile::TempDir> = None;
    loop {
        let result = (|| {
            let tree = if let Some(tree) = &current {
                let path = tree.path();
                command(
                    path,
                    "git",
                    &[
                        "fetch",
                        "--quiet",
                        "--update-shallow",
                        "origin",
                        "refs/heads/main",
                    ],
                )?;
                command(path, "git", &["merge", "--ff-only", "FETCH_HEAD"])?;
                path
            } else {
                current.insert(checkout(repo, &url)?).path()
            };
            apply(tree)
        })();
        if once {
            return result;
        }
        match result {
            Ok(report) => orbist_trace::out!("{report}"),
            Err(error) => {
                orbist_trace::err!("Configuration update failed. Retrying in one minute. {error}");
            }
        }
        thread::sleep(Duration::from_secs(60));
    }
}

fn stage(root: &Path, inputs: &Files) -> Result<(), String> {
    orbist_trace::skip!("Only captured inputs may be staged in the disposable checkout");
    for (name, bytes) in inputs {
        let path =
            ensure_inside_workspace(root, Path::new(name)).map_err(|_| "unsafe path on main")?;
        if fs::read(&path).is_ok_and(|content| content == *bytes) {
            continue;
        }
        if !name.starts_with(".orbist/")
            || !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
        {
            return Err(
                "commit changed external assets separately before proposing configuration".into(),
            );
        }
        fs::create_dir_all(path.parent().ok_or("invalid module")?)
            .and_then(|()| fs::write(&path, bytes))
            .map_err(|e| e.to_string())?;
        command(root, "git", &["--literal-pathspecs", "add", "--", name])?;
    }
    Ok(())
}

pub(super) fn propose(repo: &Path, revision: &str, inputs: &Files) -> Result<String, String> {
    orbist_trace::event!("config.propose");
    let url = command(repo, "git", &["remote", "get-url", "origin"])?;
    let tree = checkout(repo, &url)?;
    let root = tree.path();
    if command(repo, "git", &["rev-parse", "HEAD"])?
        != command(root, "git", &["rev-parse", "HEAD"])?
    {
        return Err("sync main before proposing changes".into());
    }
    let branch = format!("orbist/config-{revision}");
    command(root, "git", &["switch", "-c", &branch])?;
    stage(root, inputs)?;
    command(
        root,
        "git",
        &["commit", "-m", "Update Orbist home configuration"],
    )?;
    command(root, "git", &["push", "origin", &branch])?;
    command(
        root,
        "gh",
        &[
            "pr",
            "create",
            "--base",
            "main",
            "--head",
            &branch,
            "--title",
            "Update Orbist home configuration",
            "--body",
            &format!("Review desired configuration revision {revision}."),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clone_from_a_disallowed_protocol_is_refused() -> Result<(), String> {
        let tree = tempfile::tempdir().map_err(|e| e.to_string())?;
        let marker = tree.path().join("ran");
        let url = format!("ext::sh -c touch% {}", marker.display());
        assert!(checkout(tree.path(), &url).is_err());
        assert!(!marker.exists());
        Ok(())
    }

    #[test]
    fn follow_rejects_unapproved_transport_before_connecting() -> Result<(), String> {
        let tree = tempfile::tempdir().map_err(|e| e.to_string())?;
        let root = tree.path();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("git://{}/home", listener.local_addr().unwrap());
        command(root, "git", &["init", "-b", "main"])?;
        command(root, "git", &["remote", "add", "origin", &origin])?;
        let result = std::thread::scope(|scope| {
            let task = scope.spawn(|| follow(root, true, |_| Ok(Value::Null)));
            while !task.is_finished() {
                if listener.accept().is_ok() {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            task.join().unwrap().is_err()
        });
        assert!(result);
        Ok(())
    }

    #[test]
    fn proposal_uses_validated_bytes_and_excludes_other_edits() -> Result<(), String> {
        let tree = tempfile::tempdir().map_err(|e| e.to_string())?;
        let root = tree.path();
        command(root, "git", &["init", "-b", "main"])?;
        fs::write(root.join("private"), "unrelated").map_err(|e| e.to_string())?;
        stage(
            root,
            &[
                (ENTRY.into(), b"version=1".to_vec()),
                (".orbist/base.toml".into(), b"[defaults]".to_vec()),
            ]
            .into(),
        )?;
        assert_eq!(
            command(root, "git", &["diff", "--cached", "--name-only"])?,
            ".orbist/base.toml\n.orbist/config.toml"
        );
        Ok(())
    }
}
