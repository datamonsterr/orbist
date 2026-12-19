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
        &["Codex · Work: Disconnect", "Codex · Work: Bind crewmate"],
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
            "System 1 & Decisions",
            "Web search: Built in",
            "Helper: Image generation",
            "Task Plan",
            "Ask before spending more than $5.00",
            "Global instructions and skills: research-notes (User), release-checklist (Project)",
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
    assert_seen(
        cx,
        &[
            "Setting Usage reporting",
            "Silence (seconds)",
            "Context ceiling (tokens)",
        ],
    );
    assert!(!seen(cx, "System 1 & Decisions"));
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

#[gpui::test]
fn integrations_expand_to_permissions_and_offer_more(cx: &mut TestAppContext) {
    let (_shell, cx) = open_settings(
        cx,
        FixtureWorkspace::every_state(),
        SettingsTab::Integrations,
    );
    assert_seen(
        cx,
        &[
            "Connect: Atlassian",
            "Slack is failing",
            "Commit identity: octo-example, octo@example.com",
            "Notes to yourself: 12 notes",
            "Delete Google content: 1.2 GB",
        ],
    );
    click(cx, "GitHub: Actions");
    assert_seen(cx, &["GitHub Create issues, off"]);
    click(cx, "GitHub Create issues, off");
    assert_seen(
        cx,
        &["GitHub Create issues, on", "Create issues: asks first"],
    );
    click(cx, "GitHub: Sign out and remove");
    assert_seen(cx, &["Remove saved settings for GitHub?"]);
    click(cx, "Remove");
    assert!(!seen(cx, "GitHub is healthy"));
}

#[gpui::test]
fn secrets_are_added_and_copied_without_being_shown(cx: &mut TestAppContext) {
    let (_shell, cx) = open_settings(cx, FixtureWorkspace::every_state(), SettingsTab::Secrets);
    assert_seen(
        cx,
        &[
            "Check again",
            "PROD_DB_URL: not in use",
            "linear.app: 2 logins",
            "Bring your secrets over",
            "Export history",
            "Delete history",
        ],
    );
    click(cx, "OPENAI_API_KEY: Copy value");
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("fixture-value"));
    click(cx, "Secret name");
    type_into(cx, "DEMO_TOKEN");
    click(cx, "Secret value");
    type_into(cx, "abc123");
    click(cx, "Save secret");
    assert_seen(cx, &["DEMO_TOKEN: not in use"]);
    assert!(!seen(cx, "abc123"));
}

#[gpui::test]
fn devices_follow_the_board(cx: &mut TestAppContext) {
    let (_shell, cx) = open_settings(cx, FixtureWorkspace::every_state(), SettingsTab::Devices);
    assert_seen(
        cx,
        &[
            "An update waits on home-server: 0.8.20",
            "Studio first mate: Leave",
            "Home first mate: Take over",
            "Topology: octo-desktop, studio-mac, home-server, laptop, iPhone",
            "Add a phone",
            "100.64.0.21:7421: added 3d ago",
            "Tailscale: Connected 100.64.0.3",
        ],
    );
    click(cx, "home-server: More");
    assert_seen(cx, &["home-server: Restart Orbist", "home-server: Remove"]);
    click(cx, "home-server: Remove");
    assert!(!seen(cx, "home-server: More"));
    click(cx, "100.64.0.21:7421: End");
    assert!(!seen(cx, "100.64.0.21:7421: added 3d ago"));
}

#[gpui::test]
fn observe_joins_sessions_and_turns(cx: &mut TestAppContext) {
    let (_shell, cx) = open_settings(cx, FixtureWorkspace::every_state(), SettingsTab::Observe);
    assert_seen(
        cx,
        &[
            "Only in development and alpha builds",
            "Session first mate",
            "Turn 2: Plan the change in three steps",
            "bash pnpm test row.test.ts · exit 1, failed",
            "Done · landed on the shelf",
        ],
    );
}

#[gpui::test]
fn projects_show_delivery_and_state_dots(cx: &mut TestAppContext) {
    let (_shell, cx) = open_settings(cx, FixtureWorkspace::every_state(), SettingsTab::Projects);
    assert_seen(
        cx,
        &[
            "orbist: 1 working, 1 waiting",
            "orbist delivers As a pull request",
            "Add: Find a repo",
            "Add: Migrate a kunchenguid/firstmate setup",
            "Task key",
            "New projects go in ~/work",
            "Close settings",
        ],
    );
    click(cx, "Close settings");
    assert!(!seen(cx, "Settings page"));
}

#[gpui::test]
fn project_page_renames_tags_and_sets_rigor(cx: &mut TestAppContext) {
    let (shell, cx) = open_settings(
        cx,
        FixtureWorkspace::every_state(),
        SettingsTab::ProjectPage(1),
    );
    cx.simulate_resize(gpui::size(gpui::px(1440.0), gpui::px(3200.0)));
    assert_seen(
        cx,
        &[
            "Back: Projects",
            "Rigor, Default chosen",
            "As a pull request, chosen",
            "Cost limit, Follow app chosen",
        ],
    );
    click(cx, "Rigor: Careful");
    assert_seen(cx, &["Rigor, Careful chosen"]);
    click(cx, "Add a tag: Add");
    click(cx, "New tag");
    type_into(cx, "chore");
    click(cx, "Add a tag: Save");
    assert_seen(cx, &["Tag: chore"]);
    click(cx, "Name: Edit");
    click(cx, "Project name");
    cx.simulate_keystrokes("ctrl-a");
    type_into(cx, "atlas");
    click(cx, "Name: Rename");
    let name = shell.read_with(cx, |shell, _| {
        shell.sources().projects()[1].project.name.clone()
    });
    assert_eq!(name, "atlas");
    click(cx, "atlas: Remove");
    let count = shell.read_with(cx, |shell, _| shell.sources().projects().len());
    assert_eq!(count, 2);
}
