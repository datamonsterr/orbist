use super::*;
use orbist_cloud::Custody;
use std::fs;

#[test]
fn scoped_preview_rechecks_proof_copy_and_local_changes() -> anyhow::Result<()> {
    let folder = tempfile::tempdir()?;
    let target = folder.path().join("private-workspace");
    fs::write(&target, b"dirty")?;
    let key = PrivateKey::generate();
    let keys = Custody::new(Id::default(), key.public());
    let sealed = keys.seal(2, 1, b"recovered")?;
    let copy = Confirmed::verified(keys.pin(), &key, 2, 100, &sealed)?;
    let mut unlocked = Unlocked::new(keys.pin(), key, copy, Id::default(), target.clone())?;
    let mut view = CloudView::default();
    view.sync.last = Some((2, 100));
    let request = RestoreRequest {
        copy: Id::new(2)?,
        proof: unlocked.proof(),
    };
    let wrong = RestoreRequest {
        proof: Id::new(42)?,
        ..request.clone()
    };
    assert!(unlocked.preview(&view, &wrong).is_err());
    view.workspace = Id::new(2)?;
    assert!(unlocked.preview(&view, &request).is_err());
    view.workspace = Id::default();
    view.sync.last = Some((3, 120));
    assert!(unlocked.preview(&view, &request).is_err());
    view.sync.last = Some((2, 100));
    let Ok(Reply::RecoveryPreview(first)) = unlocked.preview(&view, &request) else {
        anyhow::bail!("preview unavailable");
    };
    assert_eq!(first.local_bytes_at_risk, 5);
    let json = serde_json::to_string(&first)?;
    assert!(!json.contains("private-workspace"));
    assert!(!json.contains("recovered"));
    assert_eq!(fs::read(&target)?, b"dirty");
    fs::write(&target, b"new")?;
    assert!(unlocked.confirm(&view, first.id).is_err());
    assert_eq!(fs::read(&target)?, b"new");
    let Ok(Reply::RecoveryPreview(next)) = unlocked.preview(&view, &request) else {
        anyhow::bail!("new preview unavailable");
    };
    assert_ne!(first.id, next.id);
    assert!(unlocked.confirm(&view, first.id).is_err());
    assert!(matches!(
        unlocked.confirm(&view, next.id),
        Ok(Reply::Restored(2))
    ));
    assert_eq!(fs::read(&target)?, b"recovered");
    assert!(unlocked.confirm(&view, next.id).is_err());
    Ok(())
}
