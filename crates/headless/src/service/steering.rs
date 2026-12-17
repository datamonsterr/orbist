use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};

use super::{
    Batch, Change, Coordinator, LocalReply, LocalRequest, Record, Scope, TaskId, desktop, json,
    refused, view, work,
};

pub(super) fn is_steer(request: &LocalRequest) -> bool {
    orbist_trace::skip!("Classifies requests before checking the current desktop grant");
    match request {
        LocalRequest::Keyed { request, .. } => is_steer(request),
        LocalRequest::SteerRun { .. } | LocalRequest::Steer { .. } => true,
        _ => false,
    }
}

pub(super) fn deliver(
    home: &mut Coordinator,
    batch: &Batch,
    key: &str,
    task: &str,
    target: &str,
    message: &str,
) -> LocalReply {
    if key.is_empty() || message.trim().is_empty() {
        return refused(&"Steering needs a message and delivery key");
    }
    let receipt = format!(
        "steer-receipt/{}",
        URL_SAFE_NO_PAD.encode(Sha256::digest(key))
    );
    let digest =
        json!(URL_SAFE_NO_PAD.encode(Sha256::digest(json!([task, target, message]).to_string())));
    match home.lookup(Scope::Engine, &receipt) {
        Ok(Some(saved)) if saved.value == digest => return LocalReply::Done,
        Ok(Some(_)) => return refused(&"This delivery key already names another steer"),
        Err(error) => return refused(&error),
        Ok(None) => {}
    }
    let runs = match desktop::runs(home) {
        Ok(runs) => runs,
        Err(error) => return refused(&error),
    };
    if !runs
        .iter()
        .any(|run| run.task == task && view::steer_target(home, run).as_deref() == Some(target))
    {
        return refused(&"This task or attempt changed. Reopen the task record to steer it.");
    }
    if let Err(error) = home.check_caller(task) {
        return refused(&error);
    }

    batch.begin();
    let result = receive(home, &TaskId(task.to_owned()), message);
    let mut changes = batch.take();
    if let Err(error) = result {
        return refused(&error);
    }
    for key in [receipt, format!("steer-delivered/{target}")] {
        changes.push(Change::Put(Record {
            scope: Scope::Engine,
            key,
            updated_at: 0,
            value: digest.clone(),
        }));
    }
    let outcome = home.commit_with(None, &changes);
    orbist_trace::event!("steering.delivery", "task": task, "committed": outcome.is_ok());
    super::done(outcome)
}

fn receive(home: &mut Coordinator, task: &TaskId, message: &str) -> anyhow::Result<()> {
    orbist_trace::skip!(
        "Engine records each inbox sequence and the service traces the final commit"
    );
    let captain = home.identity().clone();
    let generation = work::generation(home, task)?;
    work::steer(home, &captain, task, generation, message)?;
    let mut through = 0;
    for mail in work::pending(home, task)? {
        anyhow::ensure!(
            mail.task == *task && mail.generation == generation,
            "Stale steering"
        );
        through = work::receive(&mut desktop::Journal(home), &mail)?;
        anyhow::ensure!(through >= mail.sequence, "Waiting for earlier steering");
    }
    anyhow::ensure!(through > 0, "Inbox unavailable");
    work::acknowledge(home, task, through)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::service::{
        cloud::Caller,
        tests::{call, open},
    };
    use orbist_protocol::Role;

    #[test]
    fn revoked_desktop_and_stale_or_wrong_targets_never_enter_inbox() {
        let folder = tempfile::tempdir().unwrap();
        let (mut home, mut service) = open(folder.path());
        let run = desktop::Run {
            task: "t1".into(),
            state: desktop::RunState::Working,
            started: 42,
            ended: 0,
            provider: "claude".into(),
            account: String::new(),
            detail: String::new(),
            directory: std::path::PathBuf::new(),
        };
        let put = |key: &str, value| {
            Change::Put(Record {
                scope: Scope::Engine,
                key: key.into(),
                updated_at: 0,
                value,
            })
        };
        let grant = "remote/desktop/desk";
        home.commit_with(
            None,
            &[
                put("desktop/run/t1", json!(run)),
                put(grant, json!({"role":Role::Worker})),
            ],
        )
        .unwrap();
        let target = view::steer_target(&home, &run).unwrap();
        let request = |task: &str| {
            LocalRequest::SteerRun {
                task: task.into(),
                target: target.clone(),
                message: "private steer".into(),
            }
            .keyed("replay".into())
        };
        let caller = Caller::remote("desk", Role::Worker);
        assert!(crate::remote::can_steer(&home, &caller));
        home.commit_with(
            None,
            &[Change::Delete {
                scope: Scope::Engine,
                key: grant.into(),
            }],
        )
        .unwrap();
        for peer in [caller, Caller::remote("foreign", Role::Worker)] {
            let (tx, mut rx) = tokio::sync::oneshot::channel();
            service.handle_as(&mut home, request("t1"), tx, &peer);
            assert!(matches!(rx.try_recv().unwrap(), LocalReply::Refused { .. }));
        }
        assert!(matches!(
            call(&mut home, &mut service, request("t2")),
            LocalReply::Refused { .. }
        ));
        let task = TaskId("t1".into());
        work::switch_model(&mut home, &task).unwrap();
        assert!(matches!(
            call(&mut home, &mut service, request("t1")),
            LocalReply::Refused { .. }
        ));
        assert_eq!(
            work::pending(&home, &task).unwrap(),
            Vec::<orbist_protocol::Steering>::new()
        );
        assert_eq!(
            work::inbox(&desktop::Journal(&mut home), &task).unwrap(),
            Vec::<String>::new()
        );
    }
}
