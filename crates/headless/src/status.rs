use std::{
    collections::BTreeMap,
    env, io,
    path::{Path, PathBuf},
    time::Duration,
};

use orbist_fleet::{Coordinator, Liveness};
use orbist_protocol::{
    LocalReply, LocalRequest, MemberHealth, MemberHealthView, NodeKey, Role, StatusView,
};

use crate::{local, run::RunError, state};

const MISSED_BEATS: u32 = 3;
const BEAT_KNOB: &str = "ORBIST_TEST_HEARTBEAT_MS";

pub(crate) fn beat_interval(default: Duration) -> Duration {
    orbist_trace::skip!("Pure read of the heartbeat interval and its test override");
    env::var(BEAT_KNOB)
        .ok()
        .and_then(|value| value.parse().ok())
        .map_or(default, Duration::from_millis)
}

#[derive(Default)]
pub(crate) struct Contacts {
    failures: BTreeMap<NodeKey, (u64, String)>,
}

impl Contacts {
    pub(crate) fn failed(&mut self, node: &NodeKey, at_ms: u64, reason: String) {
        orbist_trace::event!("fleet.contact_failed", "at_ms": at_ms);
        self.failures.insert(node.clone(), (at_ms, reason));
    }

    pub(crate) fn view(
        &self,
        home: &Coordinator,
        now_ms: u64,
        default_beat: Duration,
    ) -> StatusView {
        orbist_trace::event!("fleet.status_read", "members": home.member_nodes().count());
        let window = beat_interval(default_beat) * MISSED_BEATS;
        let window_ms = u64::try_from(window.as_millis()).unwrap_or(u64::MAX);
        let mut members = vec![MemberHealthView {
            name: home.identity().device_name.clone(),
            role: Role::Coordinator,
            health: MemberHealth::Connected,
            last_contact_ms: Some(now_ms),
            last_failure: None,
            last_failure_ms: None,
        }];
        for node in home.member_nodes() {
            let Some(status) = home.status(node, orbist_protocol::Timestamp(now_ms)) else {
                continue;
            };
            let silent = now_ms.saturating_sub(status.last_seen.0);
            let health = match status.liveness {
                Liveness::Revoked => MemberHealth::Retired,
                _ if silent > window_ms => MemberHealth::Unreachable,
                _ => MemberHealth::Connected,
            };
            let failure = self.failures.get(node);
            let reason = match (failure, health) {
                (Some((_, reason)), _) => Some(reason.clone()),
                (None, MemberHealth::Unreachable) => {
                    Some(format!("no heartbeat for {}s", silent / 1000))
                }
                _ => None,
            };
            members.push(MemberHealthView {
                name: home.member_name(node).unwrap_or(&node.0).to_owned(),
                role: status.role,
                health,
                last_contact_ms: Some(status.last_seen.0),
                last_failure: reason,
                last_failure_ms: failure.map(|(at, _)| *at),
            });
        }
        StatusView { now_ms, members }
    }
}

pub(crate) async fn show(state: Option<PathBuf>, json: bool) -> Result<(), RunError> {
    orbist_trace::skip!("Client command; the coordinator records the status read");
    let directory = state::locate(state, "coordinator")?;
    let reply = match local::call(&directory, &LocalRequest::Status).await {
        Ok(reply) => reply,
        Err(error) => return Err(unreachable(&directory, &error).into()),
    };
    match reply {
        LocalReply::Status(view) if json => orbist_trace::out!(
            "{}",
            serde_json::to_string_pretty(&view).map_err(io::Error::other)?
        ),
        LocalReply::Status(view) => orbist_trace::out!("{}", render(&view).trim_end()),
        LocalReply::Refused { reason } => return Err(io::Error::other(reason).into()),
        _ => return Err(io::Error::other("the coordinator sent an unexpected reply").into()),
    }
    Ok(())
}

fn unreachable(directory: &Path, error: &io::Error) -> io::Error {
    orbist_trace::skip!("Pure message for the failure the caller reports");
    match error.kind() {
        io::ErrorKind::NotFound
        | io::ErrorKind::ConnectionRefused
        | io::ErrorKind::ConnectionReset => {
            let shown = directory.display();
            io::Error::other(format!(
                "no coordinator is running at {shown}; start it with orbist --headless coordinator --state {shown}"
            ))
        }
        _ => io::Error::new(
            error.kind(),
            format!(
                "cannot reach the coordinator at {}: {error}",
                directory.display()
            ),
        ),
    }
}

fn render(view: &StatusView) -> String {
    orbist_trace::skip!("Pure text rendering of a status reply");
    let mut lines = Vec::new();
    for member in &view.members {
        let role = serde_json::to_value(member.role)
            .ok()
            .and_then(|value| value.as_str().map(str::to_owned))
            .unwrap_or_default();
        let ago = member
            .last_contact_ms
            .map(|at| ago(view.now_ms.saturating_sub(at)));
        let name = &member.name;
        match (member.health, member.last_contact_ms, ago) {
            (MemberHealth::Connected, _, Some(ago)) => {
                lines.push(format!("{name} ({role}): connected, last contact {ago}"));
            }
            (MemberHealth::Unreachable, Some(at), Some(ago)) => {
                lines.push(format!(
                    "{name} ({role}): unreachable, last seen {} ({ago})",
                    utc(at)
                ));
                if let Some(reason) = &member.last_failure {
                    lines.push(format!("  last failure: {reason}"));
                }
                lines.push(format!(
                    "  recovery: check that {name} is online, then restart it with orbist --headless worker --state <its state directory>"
                ));
            }
            (MemberHealth::Retired, ..) => lines.push(format!("{name} ({role}): retired")),
            _ => lines.push(format!("{name} ({role}): {:?}", member.health)),
        }
    }
    lines.push(String::new());
    lines.join("\n")
}

fn ago(millis: u64) -> String {
    orbist_trace::skip!("Pure duration text");
    match millis / 1000 {
        0..=1 => "just now".to_owned(),
        seconds @ 2..=119 => format!("{seconds}s ago"),
        seconds @ 120..=7199 => format!("{}m ago", seconds / 60),
        seconds => format!("{}h ago", seconds / 3600),
    }
}

fn utc(millis: u64) -> String {
    orbist_trace::skip!("Pure UTC timestamp text");
    let seconds = i64::try_from(millis / 1000).unwrap_or(i64::MAX);
    let (days, rest) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_version_refusal_detail_in_status_output() {
        let detail = orbist_protocol::version_skew_detail(15, 16, 16, Some(Role::Worker));
        let view = StatusView {
            now_ms: 60_000,
            members: vec![MemberHealthView {
                name: "box".to_owned(),
                role: Role::Worker,
                health: MemberHealth::Unreachable,
                last_contact_ms: Some(1_000),
                last_failure: Some(detail.clone()),
                last_failure_ms: Some(59_000),
            }],
        };
        let output = render(&view);
        assert!(output.contains(&detail), "{output}");
        assert!(output.contains("15"), "{output}");
        assert!(output.contains("16"), "{output}");
        assert!(output.contains("update the worker"), "{output}");
    }
}
