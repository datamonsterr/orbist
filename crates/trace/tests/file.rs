use serde_json::{Value, json};
use std::{env, fs, process::Command};

#[test]
fn launch() -> Result<(), Box<dyn std::error::Error>> {
    if let Ok(action) = env::var("ORBIST_TRACE_TEST_CHILD") {
        let _guard = orbist_trace::start("test")?;
        assert!(orbist_trace::start("duplicate").is_err());
        std::thread::scope(|scope| {
            for n in 0..4 {
                scope.spawn(move || {
                    for i in 0..100 {
                        orbist_trace::event!("work", "worker": n, "index": i);
                    }
                });
            }
        });
        orbist_trace::record("import", json!({"chat":"Bearer planted"}));
        if action == "abrupt" {
            std::process::exit(0);
        }
        assert!(std::panic::catch_unwind(|| assert_ne!(action, "normal", "planted")).is_err());
        return Ok(());
    }
    let temp = tempfile::tempdir()?;
    for action in ["normal", "abrupt"] {
        let dir = temp.path().join(action);
        let output = Command::new(env::current_exe()?)
            .env("ORBIST_TRACE_TEST_CHILD", action)
            .env("ORBIST_TRACE_DIR", &dir)
            .arg("--exact")
            .arg("launch")
            .output()?;
        let stderr = String::from_utf8(output.stderr)?;
        assert!(output.status.success(), "{stderr}");
        let files = fs::read_dir(&dir)?.collect::<Result<Vec<_>, _>>()?;
        assert_eq!(files.len(), 1);
        let path = files[0].path();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(dir.metadata()?.permissions().mode() & 0o777, 0o700);
            assert_eq!(path.metadata()?.permissions().mode() & 0o777, 0o600);
        }
        let data = fs::read_to_string(&path)?;
        assert!(!data.contains("planted"));
        assert!(data.ends_with('\n'));
        let rows = data
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<Vec<Value>, _>>()?;
        let id = rows[0]["trace_id"].as_str().ok_or("missing id")?;
        assert_eq!(id.len(), 32);
        assert!(
            id.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
        assert_eq!(path, dir.join(format!("{id}.jsonl")));
        assert!(stderr.contains(id) && stderr.contains("sensitive"));
        assert_eq!(rows[0]["event"], "process.start");
        assert_eq!(rows[401]["event"], "import");
        assert_eq!(rows.len(), if action == "normal" { 404 } else { 402 });
        if action == "normal" {
            assert_eq!(rows[402]["event"], "process.panic");
            assert!(
                rows[402]["fields"]["site"]
                    .as_str()
                    .is_some_and(|s| s.contains("file.rs:"))
            );
            assert_eq!(rows[403]["event"], "process.exit");
        }
        for (i, row) in rows.iter().enumerate() {
            assert_eq!(row["seq"], i + 1);
            assert_eq!(row["trace_id"], id);
            assert!(row["ts_ms"].is_u64() && row["elapsed_ms"].is_u64());
            assert!(row["fields"].is_object());
        }
    }
    Ok(())
}
