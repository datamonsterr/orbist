use std::{env, fs, path::Path};

use orbist_domain::projects::{NavigationTarget, ProjectId};
use orbist_protocol::{
    CardKind, CardView, CrewStatus, PHONE_VERSION, PhoneMove, PhoneProject, PhoneRefusal,
    PhoneReply, PhoneRequest, PhoneSystem, PhoneTask, PhoneView, Photo, PushEnvironment, PushKind,
    PushPayload, PushRegistration, PushService, RelayPost, TurnView, WithdrawnCard,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::push::seal;

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Example {
    key: String,
    payload: PushPayload,
    sealed: String,
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Push {
    registrations: Vec<PushRegistration>,
    sealed: Vec<Example>,
    relay: RelayPost,
}

fn word(text: &str) -> String {
    text.to_owned()
}

fn view() -> PhoneView {
    PhoneView {
        projects: vec![PhoneProject {
            id: word("project-1"),
            name: word("Notes"),
            target: NavigationTarget::Project(ProjectId(1)),
        }],
        cards: [CardKind::Question, CardKind::Approval, CardKind::Outcome]
            .into_iter()
            .enumerate()
            .map(|(number, kind)| CardView {
                id: format!("card-{number}"),
                task: word("task-1"),
                kind,
                lead: word("Ready to publish?"),
                update: word("update-1"),
            })
            .collect(),
        tasks: [
            CrewStatus::Queued,
            CrewStatus::Asking,
            CrewStatus::Working,
            CrewStatus::Landed,
            CrewStatus::Failed,
        ]
        .into_iter()
        .enumerate()
        .map(|(number, status)| PhoneTask {
            task: format!("task-{number}"),
            project: word("project-1"),
            title: word("Publish the notes"),
            status,
            note: word(""),
        })
        .collect(),
        activity: vec![TurnView {
            task: word("task-1"),
            message: word("Published."),
            tokens: 120,
        }],
        moves: vec![PhoneMove {
            source: word("desk"),
            target: word("studio"),
            step: word("live_copy"),
            receiver: Some(word("installing")),
            status: word("active"),
        }],
    }
}

fn registration(service: PushService) -> PushRegistration {
    let token = match service {
        PushService::Apns => word("0a1b2c3d"),
        PushService::Fcm => "t".repeat(64),
    };
    PushRegistration {
        service,
        token,
        environment: PushEnvironment::Production,
        grant: word("1900000000.signature"),
        key: word("BwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwc"),
        withdrawals: true,
    }
}

fn requests() -> Vec<PhoneRequest> {
    let key = || word("5f0c");
    let task = || word("task-1");
    vec![
        PhoneRequest::Join {
            version: PHONE_VERSION,
            code: word("AAECAwQFBgcICQoLDA0ODw"),
            name: word("Pocket"),
            system: PhoneSystem::Ios,
        },
        PhoneRequest::Hello {
            version: PHONE_VERSION,
        },
        PhoneRequest::View { project: None },
        PhoneRequest::Watch {
            project: Some(word("project-1")),
        },
        PhoneRequest::Answer {
            key: key(),
            task: task(),
            question: word("Which branch?"),
            answer: word("main"),
        },
        PhoneRequest::Decide {
            key: key(),
            card: word("card-1"),
            update: word("update-1"),
            answer: word("Ship it"),
        },
        PhoneRequest::Message {
            key: key(),
            target: NavigationTarget::Global,
            text: word("Publish the notes"),
            photos: vec![Photo {
                data: word("/9j/4A=="),
            }],
        },
        PhoneRequest::Steer {
            key: key(),
            task: task(),
            message: word("Keep it short"),
        },
        PhoneRequest::Stop {
            key: key(),
            task: task(),
        },
        PhoneRequest::Continue {
            key: key(),
            task: task(),
        },
        PhoneRequest::Push {
            registration: Some(registration(PushService::Fcm)),
        },
        PhoneRequest::Push { registration: None },
        PhoneRequest::Leave,
    ]
}

fn replies() -> Vec<PhoneReply> {
    let refused = |code| PhoneReply::Refused {
        code,
        reason: word("why"),
    };
    vec![
        PhoneReply::Welcome {
            version: PHONE_VERSION,
            computer: word("desk"),
        },
        PhoneReply::View(Box::new(view())),
        PhoneReply::Done,
        PhoneReply::Accepted {
            task: word("task-1"),
        },
        PhoneReply::PushKept { kept: true },
        refused(PhoneRefusal::Update),
        refused(PhoneRefusal::Unpaired),
        refused(PhoneRefusal::Invite),
        refused(PhoneRefusal::Request),
    ]
}

fn sealed(key: &str, number: u8, payload: PushPayload) -> Example {
    let sealed = seal(key, [number; 12], &payload).unwrap();
    Example {
        key: key.to_owned(),
        payload,
        sealed,
    }
}

fn push() -> Push {
    let registrations = vec![
        registration(PushService::Apns),
        registration(PushService::Fcm),
    ];
    let key = registrations[0].key.clone();
    let cards = [PushKind::Card, PushKind::Reply]
        .into_iter()
        .zip(1..)
        .map(|(kind, number)| {
            sealed(
                &key,
                number,
                PushPayload::Card {
                    v: 1,
                    kind,
                    card: word("card-1"),
                    title: word("Decision · Notes"),
                    text: word("Ready to publish?"),
                    push: word("cHVzaC0x"),
                },
            )
        });
    let withdrawal = sealed(
        &key,
        3,
        PushPayload::Withdraw {
            v: 1,
            cards: vec![WithdrawnCard {
                card: word("card-1"),
                pushes: vec![word("cHVzaC0x")],
            }],
        },
    );
    let sealed: Vec<Example> = cards.chain([withdrawal]).collect();
    let relay = RelayPost {
        service: PushService::Apns,
        token: registrations[0].token.clone(),
        environment: PushEnvironment::Production,
        grant: registrations[0].grant.clone(),
        sealed: sealed[0].sealed.clone(),
    };
    Push {
        registrations,
        sealed,
        relay,
    }
}

fn gate<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(name: &str, value: &T) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../fixtures/phone")
        .join(format!("v{PHONE_VERSION}"))
        .join(name);
    let text = format!("{}\n", serde_json::to_string_pretty(value).unwrap());
    if env::var_os("ORBIST_BLESS").is_some() {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &text).unwrap();
    }
    let kept = fs::read_to_string(&path).unwrap_or_default();
    assert!(
        kept == text,
        "{} drifted from the types; rerun with ORBIST_BLESS=1 and update the phone kits",
        path.display()
    );
    assert_eq!(&serde_json::from_str::<T>(&kept).unwrap(), value);
}

#[test]
fn the_shared_phone_fixtures_match_the_types() {
    gate("requests.json", &requests());
    gate("replies.json", &replies());
    gate("push.json", &push());
}

#[test]
fn every_kind_of_message_has_a_fixture() {
    let asked: std::collections::HashSet<u8> = requests()
        .iter()
        .map(|request| match request {
            PhoneRequest::Join { .. } => 0,
            PhoneRequest::Hello { .. } => 1,
            PhoneRequest::View { .. } => 2,
            PhoneRequest::Watch { .. } => 3,
            PhoneRequest::Answer { .. } => 4,
            PhoneRequest::Decide { .. } => 5,
            PhoneRequest::Message { .. } => 6,
            PhoneRequest::Steer { .. } => 7,
            PhoneRequest::Stop { .. } => 8,
            PhoneRequest::Continue { .. } => 9,
            PhoneRequest::Push { .. } => 10,
            PhoneRequest::Leave => 11,
        })
        .collect();
    assert_eq!(asked.len(), 12);
    let answered: std::collections::HashSet<u8> = replies()
        .iter()
        .map(|reply| match reply {
            PhoneReply::Welcome { .. } => 0,
            PhoneReply::View(_) => 1,
            PhoneReply::Done => 2,
            PhoneReply::Accepted { .. } => 3,
            PhoneReply::PushKept { .. } => 4,
            PhoneReply::Refused { code, .. } => match code {
                PhoneRefusal::Update => 5,
                PhoneRefusal::Unpaired => 6,
                PhoneRefusal::Invite => 7,
                PhoneRefusal::Request => 8,
            },
        })
        .collect();
    assert_eq!(answered.len(), 9);
}
