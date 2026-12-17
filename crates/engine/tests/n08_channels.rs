use orbist_engine::execution::{
    Installation,
    ReleaseChannel::{self, Nightly, Stable},
    ReleaseManifest,
};
use serde_json::json;

fn offer(version: &str, channel: ReleaseChannel) -> ReleaseManifest {
    ReleaseManifest {
        schema_version: 1,
        version: version.to_owned(),
        channel,
        min_supported_version: "0.1.0".to_owned(),
        release_notes_url: "https://example.invalid/notes".to_owned(),
        artifacts: Vec::new(),
        changes: Vec::new(),
        highlights: Vec::new(),
    }
}

#[test]
fn nightly_accepts_promotions_and_orders_attempts_numerically() {
    let nightly = offer("v1.2.3-nightly.20261217.10", Nightly);
    assert!(nightly.eligible("1.2.3-nightly.20261217.9", Nightly));
    assert!(nightly.eligible("v1.2.3-nightly.20261216.99", Nightly));
    assert!(!nightly.eligible("1.2.3", Nightly));
    assert!(!nightly.eligible("1.2.2", Stable));
    let promoted = offer("v1.2.3", Stable);
    for channel in [Stable, Nightly] {
        assert!(promoted.eligible(&nightly.version, channel));
        assert!(!promoted.eligible("1.2.3", channel));
        assert!(!promoted.eligible("v1.2.4", channel));
        assert!(!promoted.eligible("invalid", channel));
    }
    assert!(!offer("1.2.4-nightly.20261217.1", Stable).eligible("1.2.3", Stable));
    assert!(!offer("1.2.4", Nightly).eligible("1.2.3", Stable));
    assert!(!offer("1.2.3+other", Stable).eligible("1.2.3", Stable));
}

#[test]
fn saved_alpha_and_legacy_manifests_read_as_nightly() -> serde_json::Result<()> {
    let mut saved = serde_json::to_value(Installation::default())?;
    saved["channel"] = json!("alpha");
    let installation: Installation = serde_json::from_value(saved)?;
    assert_eq!(installation.channel, Nightly);
    let mut raw = serde_json::to_value(offer("v1.2.3-alpha.1", Nightly))?;
    raw["channel"] = json!("alpha");
    let manifest: ReleaseManifest = serde_json::from_value(raw)?;
    assert_eq!(manifest.channel, Nightly);
    assert_eq!(serde_json::to_value(manifest)?["channel"], "nightly");
    Ok(())
}

#[test]
fn pages_hosts_a_feed_per_channel() {
    assert_eq!(
        Stable.feed_url(),
        "https://orbister.github.io/orbist/updates/stable/update-manifest.json"
    );
    assert_eq!(
        Nightly.feed_url(),
        "https://orbister.github.io/orbist/updates/nightly/update-manifest.json"
    );
}

#[test]
fn promoted_stable_supersedes_its_nightly() -> Result<(), &'static str> {
    use orbist_engine::execution::release_version;
    let nightly = release_version("0.2.0-nightly.20261217.1").ok_or("invalid nightly")?;
    let stable = release_version("0.2.0").ok_or("invalid stable")?;
    assert!(nightly < stable);
    assert!(offer("v0.2.0", Stable).eligible("v0.2.0-nightly.20261217.1", Nightly));
    Ok(())
}
