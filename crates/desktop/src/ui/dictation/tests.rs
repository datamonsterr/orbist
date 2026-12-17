#![allow(clippy::expect_used)]
use super::{Shell, Target, append, capture};
use orbist_engine::execution::DeviceVault;
use std::{rc::Rc, time::Duration};
use tiny_http::{Response, Server};

const KEY: &str = "sk-private-209-canary";

fn fake(replies: Vec<(u16, String)>) -> (Target, std::thread::JoinHandle<()>) {
    let server = Server::http("127.0.0.1:0").expect("bind loopback");
    let target = Target {
        base: format!("http://{}/v1", server.server_addr()),
        model: "whisper-1".into(),
        key: KEY.into(),
    };
    let handle = std::thread::spawn(move || {
        for (status, reply) in replies {
            let mut request = server
                .recv_timeout(Duration::from_secs(10))
                .expect("server")
                .expect("request");
            assert_eq!(request.url(), "/v1/audio/transcriptions");
            assert!(
                request
                    .headers()
                    .iter()
                    .any(|header| header.field.equiv("Authorization")
                        && header.value.as_str() == format!("Bearer {KEY}"))
            );
            let mut data = Vec::new();
            request
                .as_reader()
                .read_to_end(&mut data)
                .expect("multipart");
            let body = String::from_utf8_lossy(&data);
            assert!(!body.contains(KEY));
            if status == 200 {
                assert!(
                    body.contains("whisper-1")
                        && body.contains("dictation.wav")
                        && body.contains("RIFF")
                );
            }
            request
                .respond(Response::from_string(reply).with_status_code(status))
                .expect("reply");
        }
    });
    (target, handle)
}

#[test]
fn verified_vault_round_trip_and_safe_logs_and_traces() {
    let dir = tempfile::tempdir().expect("profile");
    let vault = DeviceVault::new(dir.path());
    let (mut target, server) = fake(vec![
        (400, "missing file".into()),
        (200, r#"{"text":"my idea"}"#.into()),
    ]);
    let mut trace = orbist_trace::subscribe();
    target.verify(&vault).expect("verify");
    let saved = Target::load(&vault).expect("load").expect("stored");
    assert!(!format!("{saved:?}").contains(KEY));
    let wav = capture::wav(&[1, 0, 2, 0]).expect("wav");
    assert_eq!(wav.len(), 48);
    let text = saved.post(Some(&wav)).expect("transcribe");
    assert_eq!(append("existing", &text), "existing my idea");
    server.join().expect("requests");
    let mut observed = false;
    while let Ok(event) = trace.try_recv() {
        let line = event.to_string();
        observed |= line.contains("dictation.response");
        assert!(!line.contains(KEY));
        assert!(!line.contains("my idea"));
    }
    assert!(observed);
}

#[test]
fn rejected_key_and_echo_never_reach_errors_or_drafts() {
    let (target, server) = fake(vec![
        (401, KEY.into()),
        (200, format!(r#"{{"text":"{KEY}"}}"#)),
    ]);
    let denied = target.post(None).expect_err("rejected");
    assert!(denied.contains("API key") && !denied.contains(KEY));
    let wav = capture::wav(&[0, 1]).expect("wav");
    assert!(!target.post(Some(&wav)).expect_err("echo").contains(KEY));
    server.join().expect("requests");
    assert!(
        target
            .post(None)
            .expect_err("offline")
            .contains("Cannot reach")
    );
    assert!(
        capture::wav(&[])
            .expect_err("missing input")
            .contains("Microphone")
    );
}

#[gpui::test]
fn editable_draft_and_private_input_stay_out_of_cards_and_cloud_sync(
    cx: &mut gpui::TestAppContext,
) {
    use crate::{
        fixture::FixtureWorkspace,
        ui::{self, Motion},
    };
    cx.update(ui::init);
    let (shell, cx) = cx.add_window_view(|window, cx| {
        Shell::new(
            Rc::new(FixtureWorkspace::managed()),
            Motion::Frozen(0.),
            window,
            cx,
        )
    });
    cx.update(|window, cx| {
        shell.update(cx, |shell, cx| {
            let cards = shell.cards();
            let sync = serde_json::to_string(&shell.sources().cloud().expect("managed cloud"))
                .expect("sync");
            shell
                .dictation
                .key
                .update(cx, |input, cx| input.set_value(KEY, window, cx));
            let project = shell.session.active().to_owned();
            shell
                .composer
                .update(cx, |input, cx| input.set_value("existing", window, cx));
            shell.finish_dictation(&project, Ok("my idea"), window, cx);
            assert_eq!(shell.composer_text(cx), "existing my idea");
            shell
                .composer
                .update(cx, |input, cx| input.set_value("edited", window, cx));
            assert_eq!(shell.composer_text(cx), "edited");
            assert_eq!(cards, shell.cards());
            assert!(!format!("{:?}", shell.cards()).contains(KEY));
            assert_eq!(
                sync,
                serde_json::to_string(&shell.sources().cloud()).expect("sync")
            );
            assert!(!sync.contains(KEY));
        });
    });
}
