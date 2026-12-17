use semver::Version;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReleaseChannel {
    #[default]
    Stable,
    #[serde(alias = "alpha")]
    Nightly,
}

impl ReleaseChannel {
    #[allow(non_upper_case_globals)]
    pub const Alpha: Self = Self::Nightly;

    #[must_use]
    pub fn feed_url(self) -> String {
        orbist_trace::skip!("Static Pages URL derived from a channel");
        format!(
            "https://orbister.github.io/orbist/updates/{}/update-manifest.json",
            self.name()
        )
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        orbist_trace::skip!("Pure channel label used by update status and URLs");
        match self {
            Self::Stable => "stable",
            Self::Nightly => "nightly",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Change {
    pub id: String,
    pub title: String,
    pub body: String,
    #[serde(rename = "docsPages", default)]
    pub docs_pages: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArtifactKind {
    #[default]
    Desktop,
    Headless,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Artifact {
    #[serde(default)]
    pub kind: ArtifactKind,
    pub os: String,
    pub arch: String,
    pub url: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseManifest {
    pub schema_version: u32,
    pub version: String,
    pub channel: ReleaseChannel,
    pub min_supported_version: String,
    pub release_notes_url: String,
    #[serde(default)]
    pub highlights: Vec<String>,
    #[serde(default)]
    pub changes: Vec<Change>,
    #[serde(default)]
    pub artifacts: Vec<Artifact>,
}

#[must_use]
pub fn release_version(tag: &str) -> Option<Version> {
    Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()
}

impl ReleaseManifest {
    pub(super) fn candidate(&self, selected: ReleaseChannel) -> Option<Version> {
        orbist_trace::skip!("Pure channel and version filter shared by polling and install");
        let version = release_version(&self.version)?;
        (selected == ReleaseChannel::Nightly
            || (self.channel == ReleaseChannel::Stable && version.pre.is_empty()))
        .then_some(version)
    }

    #[must_use]
    pub fn eligible(&self, installed: &str, selected: ReleaseChannel) -> bool {
        orbist_trace::skip!("Pure SemVer comparison during update checks");
        release_version(installed)
            .zip(self.candidate(selected))
            .is_some_and(|(current, offered)| offered.cmp_precedence(&current).is_gt())
    }
}
