use orbist_store::Corpus;
use serde_json::json;
use std::{fs, path::Path, process::Command};
use tempfile::tempdir;

#[test]
fn recover_provenance_export() -> Result<(), Box<dyn std::error::Error>> {
    let input = json!([{"version":1,"kind":"dispatch","id":7,"at":123,"token":"secret","transcript":"private"}]);
    if let Some(path) = std::env::var_os("ORBIST_CORPUS") {
        let pending = Corpus::stage(Path::new(&path), &input, 1)?;
        if std::env::var("ORBIST_PHASE")? == "after" {
            pending.publish()?;
        }
        std::process::exit(73)
    }
    let dir = tempdir()?;
    let path = dir.path().join("corpus.json");
    let interrupt = |phase: &str| {
        Command::new(std::env::current_exe()?)
            .args(["--exact", "recover_provenance_export"])
            .env("ORBIST_CORPUS", &path)
            .env("ORBIST_PHASE", phase)
            .status()
    };
    assert_eq!(interrupt("before")?.code(), Some(73));
    assert!(!path.exists());
    assert_eq!(interrupt("after")?.code(), Some(73));
    let published = fs::read(&path)?;
    let data: serde_json::Value = serde_json::from_slice(&published)?;
    assert_eq!(
        data["events"],
        json!([{"version":1,"kind":"dispatch","id":7,"at":123}])
    );
    assert_eq!(data["version"], 1);
    assert_eq!(data.as_object().ok_or("missing object")?.len(), 3);
    assert!(Corpus::matches(&path, &input, 1)?);
    assert!(!Corpus::matches(&path, &input, 4)?);
    assert!(!Corpus::matches(
        &path,
        &json!([{"version":1,"kind":"dispatch","id":7,"at":123}]),
        1
    )?);
    Corpus::stage(&path, &input, 1)?.publish()?;
    assert_eq!(fs::read(&path)?, published);
    Ok(())
}
