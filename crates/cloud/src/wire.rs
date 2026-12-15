use crate::{Binding, Capability, Destination, Id, Reason, Usage, check};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

pub type Digest = [u8; 32];

#[must_use]
pub fn digest(bytes: &[u8]) -> Digest {
    Sha256::digest(bytes).into()
}

#[must_use]
pub fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    bytes
        .iter()
        .flat_map(|b| [DIGITS[usize::from(b >> 4)], DIGITS[usize::from(b & 15)]])
        .map(char::from)
        .collect()
}

pub fn unhex(text: &str) -> Result<Digest, Reason> {
    if text.len() != 64 || !text.is_ascii() {
        return Err(Reason::Corrupt);
    }
    let mut out = [0; 32];
    for (slot, pair) in out.iter_mut().zip(text.as_bytes().chunks(2)) {
        let pair = std::str::from_utf8(pair).map_err(|_| Reason::Corrupt)?;
        *slot = u8::from_str_radix(pair, 16).map_err(|_| Reason::Corrupt)?;
    }
    Ok(out)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Context {
    pub workspace: Id,
    pub operation: Id,
    pub authority: u64,
    pub expected: u64,
    pub grant: Id,
    pub deadline: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Copy {
    pub revision: u64,
    pub manifest: Digest,
    pub confirmed_at: u64,
    pub destination: Destination,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SealedChunk(Vec<u8>);
impl SealedChunk {
    pub fn new(bytes: Vec<u8>) -> Result<Self, Reason> {
        check(&bytes)?;
        Ok(Self(bytes))
    }
    #[must_use]
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
    #[must_use]
    pub fn digest(&self) -> Digest {
        digest(&self.0)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SealedManifest {
    pub revision: u64,
    pub chunks: Vec<Digest>,
    pub sealed: Vec<u8>,
}
impl SealedManifest {
    pub fn new(revision: u64, chunks: Vec<Digest>, sealed: Vec<u8>) -> Result<Self, Reason> {
        check(&sealed)?;
        if chunks.len() > 4096 {
            return Err(Reason::Invalid);
        }
        Ok(Self {
            revision,
            chunks,
            sealed,
        })
    }
    #[must_use]
    pub fn digest(&self) -> Digest {
        digest(&self.sealed)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Transition {
    Freeze,
    Fence,
    Activate(Digest),
    Resume(Digest),
}
impl Transition {
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Freeze => "freeze",
            Self::Fence => "fence",
            Self::Activate(_) => "activate",
            Self::Resume(_) => "resume",
        }
    }
    #[must_use]
    pub fn proof(&self) -> Option<Digest> {
        match self {
            Self::Activate(p) | Self::Resume(p) => Some(*p),
            _ => None,
        }
    }
    #[must_use]
    pub fn preimage(&self) -> Vec<u8> {
        let mut bytes = self.name().as_bytes().to_vec();
        bytes.extend(self.proof().unwrap_or_default());
        bytes
    }
    #[must_use]
    pub fn input(&self) -> Digest {
        digest(&self.preimage())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub workspace: Id,
    pub operation: Id,
    pub epoch: u64,
    pub digest: Digest,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApprovedPlan {
    pub workspace: Id,
    pub consent: Id,
    pub selected: Vec<Binding>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ApprovedPrune {
    pub consent: Id,
    pub keep: u32,
}

#[derive(Clone, Debug)]
pub struct Offer {
    pub capability: Capability,
    pub scopes: Vec<Binding>,
    pub limits: Vec<Usage>,
    pub status: Result<(), Reason>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedBallot(pub Vec<u8>);
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedVote(pub Vec<u8>);

pub trait Witness {
    fn vote(&self, request: &SignedBallot) -> Result<SignedVote, Reason>;
}

impl Context {
    #[must_use]
    pub fn workspace_text(&self) -> String {
        self.workspace.get().to_string()
    }
    #[must_use]
    pub fn operation_text(&self) -> String {
        self.operation.get().to_string()
    }
    #[must_use]
    pub fn grant_text(&self) -> String {
        self.grant.get().to_string()
    }
}
