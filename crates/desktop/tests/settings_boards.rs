mod common;

use common::{assert_seen, click, open_settings, seen, type_into};
use gpui::TestAppContext;
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::pages::SettingsTab;

#[gpui::test]
fn every_page_offers_a_way_back(cx: &mut TestAppContext) {
    let (_shell, cx) = open_settings(cx, FixtureWorkspace::every_state(), SettingsTab::Appearance);
    assert_seen(cx, &["Back to the workspace"]);
    click(cx, "Back to the workspace");
    assert!(!seen(cx, "Settings page"));
}

#[gpui::test]
fn appearance_has_the_boards_sections(cx: &mut TestAppContext) {
    let (_shell, cx) = open_settings(cx, FixtureWorkspace::every_state(), SettingsTab::Appearance);
    assert_seen(
        cx,
        &[
            "Language: English",
            "Default card size, Usual chosen",
            "Theme: Make my own",
            "App font: Space Grotesk",
            "Reading font: Same as the app font",
            "Code font: JetBrains Mono",
            "Style: Orbist",
            "Yours: 2 styles",
            "Your own music: Describe your own",
            "Window wash: 40%",
        ],
    );
    click(cx, "Default card size: Wide");
    assert_seen(cx, &["Default card size, Wide chosen"]);
    click(cx, "App font: Change");
    assert_seen(cx, &["App font: System"]);
    click(cx, "Style: Change");
    assert_seen(cx, &["Style: Deep field"]);
    click(cx, "Group crew animation by project, on");
    assert_seen(cx, &["Group crew animation by project, off"]);
}

#[gpui::test]
fn intelligence_is_one_page_with_tabs(cx: &mut TestAppContext) {
    let (_shell, cx) = open_settings(
        cx,
        FixtureWorkspace::every_state(),
        SettingsTab::Intelligence,
    );
    assert_seen(
        cx,
        &[
            "Accounts as of 09:40",
            "Refresh",
            "Computer: This computer",
            "Computer: studio-mac",
            "Claude · Personal pace: 48% used, 44% expected, on pace or ahead, resets 3h 10m",
            "Antigravity · Personal pace: 74% used, 40% expected, behind, resets 2d",
            "Claude · Personal: active",
            "Add account: Custom API",
            "First mate model: claude-sonnet-5-5",
        ],
    );
    click(cx, "Codex · Work: More");
    assert_seen(
        cx,
        &[
            "Codex · Work: Disconnect",
            "Codex · Work: Prefer for crew work",
        ],
    );
    click(cx, "Codex · Work: Make active");
    assert_seen(cx, &["Codex · Work: active"]);
    click(cx, "Codex · Work: More");
    click(cx, "Codex · Work: Disconnect");
    assert!(!seen(cx, "Codex · Work: More"));
    click(cx, "Refresh");
    assert_seen(cx, &["Accounts as of just now"]);
    click(cx, "Tab: Models");
    assert_seen(
        cx,
        &[
            "Helper: Decisions",
            "Web search: Built in",
            "Helper: Image generation",
            "Task Plan",
            "Ask before spending more than $5.00",
            "Global instructions and skills: 2 skills",
        ],
    );
    click(cx, "medium model: claude-sonnet-5-5");
    click(cx, "medium model option: gpt-5.5");
    assert_seen(cx, &["medium model: gpt-5.5"]);
    click(cx, "Usage reporting, on");
    assert_seen(cx, &["Usage reporting, off"]);
    click(cx, "Summarize at: Each model's limit");
    assert_seen(cx, &["Summarize at Each model's limit"]);
    click(cx, "Tab: Limits");
    assert_seen(cx, &["Setting Usage reporting"]);
    assert!(!seen(cx, "Helper: Decisions"));
}

#[gpui::test]
fn usage_has_the_boards_sections(cx: &mut TestAppContext) {
    let (_shell, cx) = open_settings(cx, FixtureWorkspace::every_state(), SettingsTab::Usage);
    assert_seen(
        cx,
        &[
            "Show usage as: Tokens",
            "Work: All",
            "Wrapped",
            "Total: 18.4M tokens in 30 days",
            "Per day: 613k",
            "Per task: 219k",
            "Dec 14: 394k",
            "First mate: 34%",
            "gpt-5.5-codex: 7.0M",
            "Cache write: 420k",
            "Fix session copy symlinks: 77k tokens",
        ],
    );
    click(cx, "claude-sonnet-5-5: 5.7M");
    assert_seen(cx, &["Cache write: 290k"]);
    assert!(!seen(cx, "Add the export button: 140k tokens"));
    click(cx, "Recent tasks: See more");
    assert_seen(cx, &["Add the export button: 140k tokens"]);
    click(cx, "Work: All");
    click(cx, "Work option: orbist");
    assert!(!seen(cx, "First mate: 34%"));
}

#[gpui::test]
fn runbooks_show_the_whole_shelf(cx: &mut TestAppContext) {
    let (_shell, cx) = open_settings(cx, FixtureWorkspace::every_state(), SettingsTab::Runbooks);
    assert_seen(
        cx,
        &[
            "18 built in · 2 yours",
            "Delivery judgment: View",
            "Formal verification: experimental",
            "Weekly tidy, off",
            "Make your own",
            "Your runbooks folder: ~/Orbist/runbooks",
            "Open folder",
        ],
    );
    click(cx, "Weekly tidy, off");
    assert_seen(cx, &["Weekly tidy, on"]);
    click(cx, "Rule wording");
    type_into(cx, "Headings use sentence case");
    click(cx, "Approval: Approve");
    assert_seen(
        cx,
        &["Headings use sentence case, on", "18 built in · 3 yours"],
    );
}

#[gpui::test]
fn automation_lists_rules_and_kept_processes(cx: &mut TestAppContext) {
    let (_shell, cx) = open_settings(cx, FixtureWorkspace::every_state(), SettingsTab::Automation);
    assert_seen(
        cx,
        &[
            "Pause all, off",
            "Search automations",
            "New automation",
            "Release day check: mobile-app, Fri 16:00, Paused",
            "Build watcher: checked 14m ago, studio-mac",
        ],
    );
    click(cx, "Build watcher: Check");
    assert_seen(cx, &["Build watcher: checked just now, studio-mac"]);
    click(cx, "Build watcher: Remove");
    assert!(!seen(cx, "Build watcher: checked just now, studio-mac"));
    click(cx, "Search automations");
    type_into(cx, "sweep");
    assert!(!seen(cx, "Morning review: Open"));
    assert_seen(cx, &["Dependency sweep: Open"]);
}

#[gpui::test]
fn automation_rule_is_an_editable_form(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(
        cx,
        FixtureWorkspace::every_state(),
        SettingsTab::AutomationRule(0),
    );
    assert_seen(
        cx,
        &[
            "Back: Automation",
            "Tab: History",
            "Frequency: every day",
            "Time zone: Europe/Berlin",
            "Project: orbist",
            "Preview",
            "Save draft",
            "Turn on",
            "Delete",
        ],
    );
    click(cx, "Only if");
    type_into(cx, "the build is green");
    click(cx, "Turn on");
    let rule = shell.read_with(cx, |shell, _| shell.sources().rules()[0].clone());
    assert_eq!(rule.only_if, "the build is green");
    assert_eq!(rule.approved, None, "unseen text is never approved");
    assert_seen(cx, &[&format!("Exact text: {}", rule.declared())]);
    click(cx, "Turn on");
    assert_seen(cx, &["State: On"]);
    click(cx, "Frequency: every day");
    click(cx, "Frequency option: every Monday");
    assert_seen(cx, &["State: Changed, approve again"]);
    click(cx, "Tab: History");
    click(cx, "Back: Automation");
    assert_seen(cx, &["Morning review: Open"]);
}
