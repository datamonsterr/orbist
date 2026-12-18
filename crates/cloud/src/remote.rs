use crate::{
    ApprovedPrune, Capability, Context, Copy, Destination, Digest, Offer, Reason, Receipt,
    Resource, SealedChunk, SealedManifest, Secrets, Transition, Usage, hex,
    http::{Req, Resp, Transport, status},
    unhex,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

pub(crate) struct Auth {
    pub(crate) secrets: Arc<dyn Secrets>,
    pub(crate) name: String,
    pub(crate) header: &'static str,
    pub(crate) scheme: &'static str,
}

pub(crate) struct Remote {
    pub(crate) transport: Box<dyn Transport>,
    pub(crate) auth: Auth,
    pub(crate) destination: Destination,
}

#[derive(Serialize, Deserialize)]
struct LimitWire {
    resource: Resource,
    used: u64,
    limit: Option<u64>,
    reset: Option<u32>,
}

#[derive(Serialize, Deserialize)]
struct OfferWire {
    capability: Capability,
    scopes: Vec<crate::Binding>,
    limits: Vec<LimitWire>,
    status: Option<Reason>,
}

#[derive(Serialize, Deserialize)]
struct CopyWire {
    revision: u64,
    manifest: String,
    confirmed_at: u64,
}

#[derive(Serialize, Deserialize)]
struct PublishWire {
    revision: u64,
    chunks: Vec<String>,
    sealed: String,
}

#[derive(Serialize, Deserialize)]
struct TransitionWire {
    step: String,
    proof: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct ReceiptWire {
    epoch: u64,
    digest: String,
}

#[derive(Serialize, Deserialize)]
struct PruneWire {
    keep: u32,
    consent: crate::Id,
}

#[derive(Serialize, Deserialize)]
struct PutWire {
    digest: String,
}

pub(crate) fn usage(
    resource: Resource,
    used: u64,
    limit: Option<u64>,
    reset: Option<u32>,
) -> Usage {
    let mut usage = Usage::empty(resource);
    usage.used = used;
    usage.limit = limit.unwrap_or(u64::MAX);
    usage.reset = reset.map(crate::Month::from_raw);
    usage
}

impl Remote {
    pub(crate) fn call(&self, request: Req, ctx: Option<&Context>) -> Result<Resp, Reason> {
        orbist_trace::skip!("Transport carries private bearer credentials");
        let secret = self.auth.secrets.secret(&self.auth.name)?;
        let mut request = request.header(
            self.auth.header,
            if self.auth.scheme.is_empty() {
                secret.to_string()
            } else {
                format!("{} {}", self.auth.scheme, secret.as_str())
            },
        );
        if let Some(ctx) = ctx {
            request = request
                .header("x-orbist-operation", ctx.operation_text())
                .header("x-orbist-epoch", ctx.authority.to_string())
                .header("x-orbist-expected", ctx.expected.to_string())
                .header("x-orbist-grant", ctx.grant_text())
                .header("x-orbist-deadline", ctx.deadline.to_string());
        }
        self.transport.send(&request)
    }

    fn workspace(ctx: &Context) -> String {
        format!("/v1/workspaces/{}", ctx.workspace_text())
    }

    fn checked(response: Resp) -> Result<Resp, Reason> {
        if (200..300).contains(&response.status) {
            Ok(response)
        } else {
            Err(status(response.status))
        }
    }

    pub(crate) fn inspect(&self, ctx: &Context) -> Result<Vec<Offer>, Reason> {
        let response = Self::checked(self.call(Req::new("GET", "/v1/offers"), Some(ctx))?)?;
        let offers: Vec<OfferWire> = response.json()?;
        Ok(offers
            .into_iter()
            .map(|o| Offer {
                capability: o.capability,
                scopes: o.scopes,
                limits: o
                    .limits
                    .into_iter()
                    .map(|l| usage(l.resource, l.used, l.limit, l.reset))
                    .collect(),
                status: o.status.map_or(Ok(()), Err),
            })
            .collect())
    }

    pub(crate) fn head(&self, ctx: &Context) -> Result<Option<Copy>, Reason> {
        let path = format!("{}/head", Self::workspace(ctx));
        let response = self.call(Req::new("GET", path), Some(ctx))?;
        if response.status == 404 {
            return Ok(None);
        }
        let wire: CopyWire = Self::checked(response)?.json()?;
        Ok(Some(Copy {
            revision: wire.revision,
            manifest: unhex(&wire.manifest)?,
            confirmed_at: wire.confirmed_at,
            destination: self.destination,
        }))
    }

    pub(crate) fn put(&self, ctx: &Context, chunk: &SealedChunk) -> Result<Digest, Reason> {
        let expected = chunk.digest();
        let path = format!("{}/chunks/{}", Self::workspace(ctx), hex(&expected));
        let request = Req::new("PUT", path)
            .header("content-type", "application/octet-stream")
            .body(chunk.bytes().to_vec());
        let wire: PutWire = Self::checked(self.call(request, Some(ctx))?)?.json()?;
        if unhex(&wire.digest)? != expected {
            return Err(Reason::Corrupt);
        }
        Ok(expected)
    }

    pub(crate) fn get(&self, ctx: &Context, digest: Digest) -> Result<SealedChunk, Reason> {
        let path = format!("{}/chunks/{}", Self::workspace(ctx), hex(&digest));
        let response = self.call(Req::new("GET", path), Some(ctx))?;
        if response.status == 404 {
            return Err(Reason::Unavailable);
        }
        let chunk = SealedChunk::new(Self::checked(response)?.body)?;
        if chunk.digest() != digest {
            return Err(Reason::Corrupt);
        }
        Ok(chunk)
    }

    pub(crate) fn publish(&self, ctx: &Context, manifest: &SealedManifest) -> Result<Copy, Reason> {
        let body = PublishWire {
            revision: manifest.revision,
            chunks: manifest.chunks.iter().map(|c| hex(c)).collect(),
            sealed: STANDARD.encode(&manifest.sealed),
        };
        let path = format!("{}/publish", Self::workspace(ctx));
        let request = Req::new("POST", path).json(&body)?;
        let wire: CopyWire = Self::checked(self.call(request, Some(ctx))?)?.json()?;
        let copy = Copy {
            revision: wire.revision,
            manifest: unhex(&wire.manifest)?,
            confirmed_at: wire.confirmed_at,
            destination: self.destination,
        };
        if copy.manifest != manifest.digest() || copy.revision != manifest.revision {
            return Err(Reason::Corrupt);
        }
        Ok(copy)
    }

    pub(crate) fn transition(&self, ctx: &Context, step: &Transition) -> Result<Receipt, Reason> {
        let body = TransitionWire {
            step: step.name().to_owned(),
            proof: step.proof().map(|p| hex(&p)),
        };
        let path = format!("{}/transition", Self::workspace(ctx));
        let request = Req::new("POST", path).json(&body)?;
        let wire: ReceiptWire = Self::checked(self.call(request, Some(ctx))?)?.json()?;
        let receipt = Receipt {
            workspace: ctx.workspace,
            operation: ctx.operation,
            epoch: wire.epoch,
            digest: unhex(&wire.digest)?,
        };
        if receipt.digest != step.input() {
            return Err(Reason::Corrupt);
        }
        Ok(receipt)
    }

    pub(crate) fn receipt(&self, ctx: &Context) -> Result<Option<Receipt>, Reason> {
        let path = format!("{}/receipts/{}", Self::workspace(ctx), ctx.operation_text());
        let response = self.call(Req::new("GET", path), Some(ctx))?;
        if response.status == 404 {
            return Ok(None);
        }
        let wire: ReceiptWire = Self::checked(response)?.json()?;
        Ok(Some(Receipt {
            workspace: ctx.workspace,
            operation: ctx.operation,
            epoch: wire.epoch,
            digest: unhex(&wire.digest)?,
        }))
    }

    pub(crate) fn prune(&self, ctx: &Context, plan: &ApprovedPrune) -> Result<Usage, Reason> {
        let body = PruneWire {
            keep: plan.keep,
            consent: plan.consent,
        };
        let path = format!("{}/prune", Self::workspace(ctx));
        let request = Req::new("POST", path).json(&body)?;
        let wire: LimitWire = Self::checked(self.call(request, Some(ctx))?)?.json()?;
        Ok(usage(wire.resource, wire.used, wire.limit, wire.reset))
    }

    pub(crate) fn witness_vote(
        &self,
        workspace: &str,
        request: &crate::SignedBallot,
    ) -> Result<crate::SignedVote, Reason> {
        #[derive(serde::Serialize)]
        struct BallotBody {
            ballot: String,
        }
        #[derive(serde::Deserialize)]
        struct VoteBody {
            vote: String,
        }
        orbist_trace::event!("cloud.remote_witness_vote", "workspace": workspace);
        if !crate::witness::valid_workspace(workspace) {
            return Err(Reason::Invalid);
        }
        let body = BallotBody {
            ballot: STANDARD.encode(&request.0),
        };
        let path = format!("/v1/workspaces/{workspace}/witness/vote");
        let http = Req::new("POST", path).json(&body)?;
        let reply: VoteBody = Self::checked(self.call(http, None)?)?.json()?;
        let raw = STANDARD.decode(&reply.vote).map_err(|_| Reason::Corrupt)?;
        Ok(crate::SignedVote(raw))
    }
}
