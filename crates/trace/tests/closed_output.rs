use std::{
    error::Error,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

fn sources(folder: &Path, found: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        if path.is_dir() {
            sources(&path, found)?;
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
    Ok(())
}

#[test]
fn writer() {
    if std::env::var_os("ORBIST_CLOSED_OUTPUT").is_none() {
        return;
    }
    std::thread::sleep(std::time::Duration::from_millis(200));
    for _ in 0..3 {
        orbist_trace::out!("line {}", 1);
        orbist_trace::err!("line {}", 2);
    }
    std::process::exit(7);
}

#[test]
fn writing_after_the_terminal_closes_does_not_panic() -> Result<(), Box<dyn Error>> {
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--exact", "writer", "--nocapture"])
        .env("ORBIST_CLOSED_OUTPUT", "1")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    drop(child.stderr.take());
    let mut first = [0];
    let mut stdout = child.stdout.take().ok_or("no output")?;
    std::io::Read::read_exact(&mut stdout, &mut first)?;
    drop(stdout);
    assert_eq!(child.wait()?.code(), Some(7));
    Ok(())
}

#[test]
fn shipped_code_never_uses_the_panicking_print_macros() -> Result<(), Box<dyn Error>> {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("no crates folder")?;
    let mut found = Vec::new();
    for entry in fs::read_dir(crates)? {
        let folder = entry?.path();
        if folder.ends_with("xtask") || !folder.join("src").is_dir() {
            continue;
        }
        sources(&folder.join("src"), &mut found)?;
    }
    assert!(found.len() > 100, "{}", found.len());
    let mut offenders = Vec::new();
    for path in found {
        let text = fs::read_to_string(&path)?;
        if [concat!("print", "ln!("), concat!("print", "!(")]
            .iter()
            .any(|name| text.contains(name))
        {
            offenders.push(path);
        }
    }
    assert_eq!(offenders, [] as [PathBuf; 0]);
    Ok(())
}
