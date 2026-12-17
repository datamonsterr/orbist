#![cfg(unix)]
use super::super::tests::{call, open};
use super::*;
use orbist_protocol::{Command, LocalRequest};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixStream,
};

const SITE: &str = "https://example.test";

fn endpoint(mut stream: UnixStream) -> Vec<String> {
    let mut typed = vec![];
    let mut password = false;
    for command in BufReader::new(stream.try_clone().unwrap()).split(0) {
        let message: serde_json::Value = serde_json::from_slice(&command.unwrap()).unwrap();
        let result = match message["method"].as_str().unwrap() {
            "Page.navigate" => json!({}),
            "Page.getFrameTree" => json!({"frameTree":{"frame":{"id":"f","url":SITE}}}),
            "Page.createIsolatedWorld" => json!({"executionContextId":1}),
            "Runtime.evaluate" => {
                let expression = message["params"]["expression"].as_str().unwrap();
                if expression.contains("nodes[1]") {
                    password = true;
                }
                if expression.contains("nodes[0]") {
                    password = false;
                }
                json!({"result":{"value":{"text":"Mail","address":SITE,"controls":["Name","Password"],"held":false,"password":password,"grants":[]}}})
            }
            "Input.insertText" => {
                typed.push(message["params"]["text"].as_str().unwrap().to_owned());
                json!({})
            }
            _ => unreachable!(),
        };
        serde_json::to_writer(&mut stream, &json!({"id":message["id"],"result":result})).unwrap();
        stream.write_all(&[0]).unwrap();
    }
    typed
}

#[test]
fn task_browser_handoff_and_private_sign_in() {
    let folder = tempfile::tempdir().unwrap();
    let (mut home, mut service) = open(folder.path());
    let LocalReply::Accepted { task } = call(
        &mut home,
        &mut service,
        LocalRequest::Submit(Command::Ask {
            request: orbist_protocol::RequestId("browser".into()),
            target: orbist_domain::projects::NavigationTarget::Global,
            capture: orbist_protocol::Capture::Typed("Check mail".into()),
        }),
    ) else {
        panic!("expected task")
    };
    service.refresh(&mut home);
    let (client, server) = UnixStream::pair().unwrap();
    let fake = std::thread::spawn(move || endpoint(server));
    service.browsers.0.insert(
        task.clone(),
        Chrome::fake(SITE, client.try_clone().unwrap(), client),
    );
    let mut send = |action| {
        call(
            &mut home,
            &mut service,
            LocalRequest::Browser {
                task: task.clone(),
                action,
            },
        )
    };
    let open = || Action::Open(SITE.into());
    assert!(matches!(send(open()), LocalReply::Refused { .. }));
    assert!(matches!(
        send(Action::Grant(SITE.into())),
        LocalReply::Output(_)
    ));
    assert!(matches!(
        send(Action::Open("https://other.test".into())),
        LocalReply::Refused { .. }
    ));
    assert!(matches!(send(open()),LocalReply::Output(frame) if frame["text"]=="Mail"));
    assert!(matches!(send(Action::Take),LocalReply::Output(frame) if frame["held"]==true));
    assert!(matches!(
        send(Action::AgentInput("stale".into())),
        LocalReply::Refused { .. }
    ));
    for action in [
        Action::Click(0),
        Action::Input("captain".into()),
        Action::Click(1),
        Action::SignIn("private-password".into()),
        Action::Click(0),
        Action::Return,
        Action::AgentInput("continued".into()),
        Action::Revoke(SITE.into()),
    ] {
        assert!(matches!(send(action), LocalReply::Output(_)));
    }
    assert!(matches!(send(open()), LocalReply::Refused { .. }));
    assert_eq!(
        fake.join().unwrap(),
        ["captain", "private-password", "continued"]
    );
    assert!(
        !format!("{:?}", work::browser_state(&home, &TaskId(task)).unwrap())
            .contains("private-password")
    );
}
