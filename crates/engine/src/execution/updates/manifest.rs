use semver::Version;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReleaseChannel {
    #[default]
    Stable,
    Alpha,
}

impl ReleaseChannel {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Alpha => "alpha",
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
    #[must_use]
    pub fn eligible(&self, installed: &str, selected: ReleaseChannel) -> bool {
        let (Some(current), Some(offered)) =
            (release_version(installed), release_version(&self.version))
        else {
            return false;
        };
        let channel_allows = selected == ReleaseChannel::Alpha
            || (self.channel == ReleaseChannel::Stable && offered.pre.is_empty());
        channel_allows && offered > current
    }
}
