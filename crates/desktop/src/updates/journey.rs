use std::{fs, os::unix::fs::PermissionsExt};

use super::{
    release::{publish, script},
    *,
};

#[test]
fn local_signed_feed_installs_then_shows_one_notice_and_keeps_history() -> anyhow::Result<()> {
    orbist_trace::skip!("Disposable journal and signed localhost feed");
    let temp = tempfile::tempdir()?;
    let program = temp.path().join("orbist");
    let journal = temp.path().join("journal.redb");
    let mut store = Store::open(&journal)?;
    assert!(startup(&store, VERSION)?.0.is_none());
    fs::write(&program, script(VERSION, 0))?;
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
    let new = script("0.2.0", 0);
    let feed = publish(&new, false, false)?;
    let (banner, offer) = check_with(
        &Preferences::default(),
        &program,
        Some(&feed.key),
        Some(&feed.url),
    )?
    .expect("available");
    assert!(matches!(banner, Banner::Available(_, true)));
    let result = install_with(offer, ReleaseChannel::Stable, &mut store)?;
    assert!(matches!(result, Banner::Installed(path) if path == program));
    assert_eq!(fs::read_to_string(&program)?, new);
    assert!(matches!(
        startup(&store, VERSION)?.0,
        Some(Banner::Failed(Failure::Restart))
    ));
    drop(store);
    let mut store = Store::open(&journal)?;
    let (notice, _) = startup(&store, "0.2.0")?;
    assert!(
        matches!(notice, Some(Banner::Changed(ref upgrade)) if upgrade.highlights[0].title == "Update history" && upgrade.notes_url == "https://example.invalid/notes")
    );
    dismiss(&mut store)?;
    drop(store);
    let (notice, history) = startup(&Store::open(&journal)?, "0.2.0")?;
    assert!(notice.is_none());
    assert_eq!(
        history.expect("last successful update").highlights[0].body,
        "Read earlier notes"
    );
    Ok(())
}

#[test]
fn rejects_forgery_and_rolls_back_unhealthy_release_without_blocking_work() -> anyhow::Result<()> {
    orbist_trace::skip!("Only temporary scripts are replaced and probed");
    for (forged, failure) in [(true, Failure::Verification), (false, Failure::RolledBack)] {
        let temp = tempfile::tempdir()?;
        let program = temp.path().join("orbist");
        let original = script(VERSION, 0);
        fs::write(&program, &original)?;
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755))?;
        let mut store = Store::open(&temp.path().join("journal.redb"))?;
        let feed = publish(&script("0.2.0", 1), false, forged)?;
        let prefs = Preferences {
            automatic: true,
            ..Preferences::default()
        };
        let (_, offer) = check_with(&prefs, &program, Some(&feed.key), Some(&feed.url))?
            .expect("signed manifest");
        let result = install_with(offer, prefs.channel, &mut store)?;
        assert!(matches!(result, Banner::Failed(reason) if reason == failure));
        assert_eq!(fs::read_to_string(&program)?, original);
        let state = update_state(&store, DESKTOP)?;
        assert!(state.admits());
        assert_eq!(state.installation.version, VERSION);
        let (notice, history) = startup(&store, VERSION)?;
        assert!(history.is_none());
        if forged {
            assert!(notice.is_none());
        } else {
            assert!(matches!(notice, Some(Banner::Failed(Failure::RolledBack))));
        }
    }
    Ok(())
}
