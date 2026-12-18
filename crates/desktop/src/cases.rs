use crate::card::{
    Card, Chip, Figure, Hotkey, Spot, StepState, Tone, fact, primary, secondary, step,
};
use crate::model::{CrewState, Crewmate};

#[must_use]
pub fn crew_card(crew: &Crewmate) -> Card {
    orbist_trace::skip!("Pure view projection from Crewmate to Card");
    let byline = format!("{} · {} · {}", crew.key, crew.provider.name(), crew.elapsed);
    let chip = match crew.state {
        CrewState::Asking => Chip::Decision,
        CrewState::Failed => Chip::Attention,
        CrewState::Queued | CrewState::Blocked | CrewState::Working | CrewState::Landed => {
            Chip::Note
        }
    };
    let card = Card::new(&crew.key, chip, &crew.title, &byline).lead(&crew.note);
    match crew.state {
        CrewState::Asking => card
            .choices(&[
                "Pair one computer now",
                "Add a worker computer later",
                "Skip pairing for now",
            ])
            .action(primary("Choose"))
            .action(secondary("Not now", Hotkey::Primary("shift-m"))),
        CrewState::Failed => card
            .steps(
                "What happened",
                vec![
                    step("Task started", StepState::Done),
                    step(&crew.note, StepState::Failed),
                ],
            )
            .action(primary("Retry"))
            .action(secondary("Not now", Hotkey::Primary("shift-m"))),
        CrewState::Queued | CrewState::Blocked | CrewState::Working | CrewState::Landed => card
            .facts(vec![
                fact("Files", &crew.files),
                fact("Time", &crew.elapsed),
            ])
            .action(primary("Got it")),
    }
}

#[must_use]
pub fn sign_in() -> Card {
    Card::new(
        "sign-in",
        Chip::Attention,
        "Claude needs you to sign in",
        "claude · work account",
    )
    .lead("Its sign-in ran out. 3 tasks are paused.")
    .figure(Figure::SignIn {
        wait: "Not signed in on this computer".to_owned(),
    })
    .action(primary("Sign in"))
    .action(secondary("Keep waiting", Hotkey::Primary("shift-m")))
}

#[must_use]
pub fn allowance() -> Card {
    Card::new(
        "allowance",
        Chip::Attention,
        "Claude is out of allowance",
        "claude · resets in 2h 10m",
    )
    .lead("Moved tasks start a new conversation on Codex.")
    .rows(
        "Allowance",
        vec![
            fact("Claude", "100%, resets in 2h 10m").tone(Tone::Lava),
            fact("Codex", "38%, has room"),
        ],
    )
    .action(primary("Make Codex active"))
    .action(secondary("Open settings", Hotkey::Primary(",")))
}

#[must_use]
pub fn stalled() -> Card {
    Card::new(
        "stalled",
        Chip::Attention,
        "Crewmate stopped moving",
        "FM3K-118 · codex · 24m",
    )
    .lead("FM3K-118 has been stuck for 1h 20m")
    .figure(Figure::Timeline {
        stuck: "1h 20m".to_owned(),
    })
    .action(primary("Nudge"))
    .action(secondary("Back to backlog", Hotkey::None))
    .action(secondary("Discard", Hotkey::None))
}

#[must_use]
pub fn turn_failed() -> Card {
    Card::new(
        "turn-failed",
        Chip::Attention,
        "The turn failed",
        "FM3K-118 · codex · 6m",
    )
    .lead("Nothing was lost. The task keeps its place.")
    .figure(Figure::Log {
        lines: [
            "$ turn 14 · provider reply",
            "✕ 503 service unavailable",
            "  the provider asked to try again later",
        ]
        .map(str::to_owned)
        .to_vec(),
    })
    .action(primary("Retry"))
    .action(secondary("Discard", Hotkey::None))
}

#[must_use]
pub fn setup() -> Card {
    Card::new(
        "setup",
        Chip::Setup,
        "Finish setting up Antigravity",
        "antigravity · first use",
    )
    .lead("Crewmates cannot use it until its command line tool is installed.")
    .steps(
        "Setup",
        vec![
            step("Account signed in", StepState::Done),
            step("Command line tool", StepState::Current),
        ],
    )
    .action(primary("Install tool"))
    .action(secondary("Not now", Hotkey::Primary("shift-m")))
}

#[must_use]
pub fn consent() -> Card {
    Card::new(
        "consent",
        Chip::Secrets,
        "Give 2 secrets to codex?",
        "FM3K-118 · 1 of 2 asks",
    )
    .lead("The crew can use them for this task. Values stay in your keyring.")
    .rows(
        "Secrets",
        vec![
            fact("OPENAI_API_KEY", "OPENAI_API_KEY=sk-example-0001"),
            fact("RELEASE_KEY", "RELEASE_KEY=example-0002"),
        ],
    )
    .action(primary("Allow for this task"))
    .action(secondary("Always allow", Hotkey::Primary("2")))
    .action(secondary("Not now", Hotkey::Escape))
}

#[must_use]
pub fn required_action() -> Card {
    Card::new(
        "required",
        Chip::RequiredAction,
        "Sign the helper on your Mac",
        "FM3K-115 · step 1 of 1",
    )
    .lead("FM3K-115 waits on this step. It needs this Mac's keychain; the crew cannot reach it.")
    .facts(vec![fact("Target", "this computer, in the folder orbist")])
    .figure(Figure::Command {
        shell: "pnpm codesign:local".to_owned(),
        done_when: "Done when the command exits with status 0.".to_owned(),
    })
    .action(primary("Run in Terminal").key(Hotkey::Primary("r")))
    .action(secondary("I ran it", Hotkey::Primary(".")))
}

#[must_use]
pub fn questions() -> Card {
    Card::new(
        "questions",
        Chip::Guide,
        "A few questions before the plan",
        "FM3K-132 · claude",
    )
    .lead("Question 1 of 3: which platforms matter first?")
    .steps(
        "Questions",
        vec![
            step("Which platforms matter first?", StepState::Current),
            step("When should it release?", StepState::Waiting),
            step("Who signs the builds?", StepState::Waiting),
        ],
    )
    .choices(&["Linux first", "macOS first", "Both together"])
    .action(primary("Send answers").key(Hotkey::PrimaryEnter))
}

#[must_use]
pub fn plan() -> Card {
    Card::new(
        "plan",
        Chip::Decision,
        "Approve the plan?",
        "FM3K-112 · claude",
    )
    .lead("Four steps; the last two can run together.")
    .steps(
        "Plan",
        vec![
            step("Split deliveries", StepState::Done),
            step("Move owners", StepState::Current).after("Split deliveries"),
            step("Update docs", StepState::Waiting).after("Move owners"),
            step("Run journeys", StepState::Waiting).after("Move owners"),
        ],
    )
    .action(primary("Approve plan"))
}

#[must_use]
pub fn merge() -> Card {
    Card::new(
        "merge",
        Chip::Merge,
        "Safe to merge: the iOS framework search path fix",
        "FM3K-115 · codex · 18m",
    )
    .lead("App and widget open before iOS 26. Signing untouched.")
    .facts(vec![
        fact("Files", "6"),
        fact("Lines", "+136 -16"),
        fact("Checks", "12 / 12"),
        fact("Risk", "Low").tone(Tone::Accent),
    ])
    .rows(
        "What changed",
        vec![
            fact("embed-frameworks.sh", "+88"),
            fact("project.pbxproj", "+12 -4"),
            fact("bundle-search.test.ts", "+36"),
        ],
    )
    .detail(
        "Review evidence",
        &["12 of 12 checks passed", "Widget journey recorded"],
    )
    .detail(
        "After merging, you need to",
        &["Sign the helper on your Mac", "Run pnpm codesign:local"],
    )
    .notes(&["only you · 1 step", ""])
    .detail(
        "After merging, the crew starts",
        &[
            "Update the iOS docs",
            "Re-run the widget journey once FM3K-120 merges too",
        ],
    )
    .notes(&[
        "a crewmate · working copy",
        "starts once FM3K-120 merges too",
    ])
    .detail("Steps only you can do", &["Add RELEASE_KEY to Secrets"])
    .notes(&["the crew cannot see it"])
    .action(primary("Merge when checks pass").key(Hotkey::PrimaryEnter))
    .action(secondary("Keep for later", Hotkey::Primary("shift-m")))
    .action(secondary("Discard", Hotkey::None))
}

#[must_use]
pub fn ended() -> Card {
    Card::new(
        "ended",
        Chip::Ended,
        "Pick a release window",
        "FM3K-131 · cursor · ended",
    )
    .lead("The first mate ended this card after you saw it.")
    .choices(&["Friday", "Monday"])
    .action(primary("Send"))
}

#[must_use]
pub fn evidence_card() -> Card {
    Card::new(
        "evidence",
        Chip::Note,
        "The widget journey passed",
        "FM3K-120 · antigravity · 9m",
    )
    .lead("Three recordings back the result.")
    .rows(
        "Evidence",
        vec![
            fact("widget.png", "picture"),
            fact("journey.log", "file"),
            fact("home.png", "picture"),
        ],
    )
    .evidence(&["widget.png", "journey.log", "home.png"])
    .action(primary("Open evidence"))
}

#[must_use]
pub fn tradeoff() -> Card {
    let spot = |label: &str, x, y, note: &str| Spot {
        label: label.to_owned(),
        x,
        y,
        note: note.to_owned(),
    };
    Card::new(
        "tradeoff",
        Chip::Decision,
        "Which queue should deliveries use?",
        "FM3K-121 · claude",
    )
    .figure(Figure::Tradeoff {
        x: "speed".to_owned(),
        y: "safety".to_owned(),
        options: vec![
            spot("In memory", 0.9, 0.2, "fastest, lost on restart"),
            spot("SQLite", 0.6, 0.8, "durable, one local file"),
            spot("Remote queue", 0.3, 0.6, "needs a running service"),
        ],
    })
    .choices(&["In memory", "SQLite", "Remote queue"])
    .action(primary("Use SQLite"))
    .action(secondary("Ask more", Hotkey::Primary("4")))
}

#[must_use]
pub fn visual_edit() -> Card {
    Card::new(
        "before-after",
        Chip::Decision,
        "Keep the tighter card header?",
        "FM3K-122 · codex",
    )
    .figure(Figure::BeforeAfter {
        before: "header on two lines".to_owned(),
        after: "header on one line".to_owned(),
    })
    .action(primary("Keep it"))
}

#[must_use]
pub fn prototype() -> Card {
    Card::new(
        "prototype",
        Chip::Decision,
        "Tune the card drop speed",
        "FM3K-124 · claude · preview",
    )
    .lead("Slower default after your last pick.")
    .figure(Figure::Prototype {
        caption: "Working preview".to_owned(),
        controls: vec!["Calm".to_owned(), "Snappy".to_owned()],
    })
    .detail("Checks", &["lint passed", "drop journey passed"])
    .detail("Review evidence", &["drop.webm recorded on this computer"])
    .action(primary("Keep 1.8s").key(Hotkey::PrimaryEnter))
    .action(secondary("Ask more", Hotkey::Primary("2")))
}

#[must_use]
pub fn timing() -> Card {
    Card::new(
        "motion",
        Chip::Decision,
        "Which drop motion for closed cards?",
        "FM3K-120 · antigravity",
    )
    .figure(Figure::Motion {
        caption: "Drop away".to_owned(),
        millis: 220,
    })
    .action(primary("Use this motion"))
}

#[must_use]
pub fn handoff() -> Card {
    Card::new(
        "swimlane",
        Chip::Decision,
        "Who holds the release handoff?",
        "FM3K-126 · codex",
    )
    .figure(Figure::Swimlane {
        caption: "Handoff".to_owned(),
        lanes: vec![
            fact("You", "approve, then sign"),
            fact("First mate", "waits on your signature").tone(Tone::Accent),
            fact("Crewmate", "publishes"),
        ],
    })
    .action(primary("Approve handoff"))
}

#[must_use]
pub fn notes() -> Vec<Card> {
    let note = |id: &str, title: &str| {
        Card::new(id, Chip::Note, title, "FM3K-115 · codex · 18m")
            .lead("Nothing to decide. Signing untouched.")
            .facts(vec![
                fact("Files", "6"),
                fact("Lines", "+136 -16"),
                fact("Checks", "12 / 12"),
                fact("Risk", "Low").tone(Tone::Accent),
            ])
            .detail("More", &["Full record"])
            .action(primary("Got it"))
    };
    vec![
        note("diff", "Fix the iOS framework search path")
            .verdict("Ready to merge")
            .patch(
                "queue.rs",
                &[
                    "- let retries = 1;",
                    "+ let retries = policy.retries();",
                    "+ queue.hold_until(retries);",
                ],
            )
            .claims(&[
                "App and widget open before iOS 26",
                "Signing untouched",
                "New test covers both bundles",
            ])
            .rows(
                "Files changed",
                vec![
                    fact("queue.rs", "+90 -4").tone(Tone::Accent),
                    fact("retry.rs", "+24 -6"),
                    fact("lib.rs", "+2"),
                    fact("queue_test.rs", "+14"),
                    fact("docs/queue.md", "+4 -4"),
                    fact("Cargo.toml", "+2 -2"),
                ],
            ),
        note("checks", "Checks strip").rows(
            "Checks",
            vec![
                fact("unit", "passed"),
                fact("journey", "failed").tone(Tone::Lava),
            ],
        ),
        note("plan-note", "Plan graph").steps(
            "Plan",
            vec![
                step("Read", StepState::Done),
                step("Write", StepState::Current).after("Read"),
            ],
        ),
        note("timeline", "Run timeline").steps(
            "Run",
            vec![
                step("Started", StepState::Done),
                step("Broke on the build", StepState::Failed),
            ],
        ),
        note("metric", "Metric delta").rows(
            "Bundle size",
            vec![
                fact("Before", "4.1 MB"),
                fact("After", "3.6 MB").tone(Tone::Accent),
            ],
        ),
        note("sources", "Evidence map").rows(
            "Sources",
            vec![
                fact("design.md", "cited").tone(Tone::Accent),
                fact("product.md", "cited"),
            ],
        ),
    ]
}
