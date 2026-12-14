mod common;

use common::{assert_spoken, open_rows, seen};
use gpui::TestAppContext;
use orbist_desktop::flows::{Feedback, Project};

#[gpui::test]
fn create_folder_projects(cx: &mut TestAppContext) {
    let bare = Project::new("~/work/fieldnotes", "Make notes searchable", &[]);
    assert!(
        bare.rows()
            .iter()
            .all(|row| !row.label.starts_with("Git") && row.label != "Delivery target")
    );
    let multi = Project::new("~/work/apps", "Two apps, one goal", &["ios", "web"]);
    assert_eq!(multi.goal, "Two apps, one goal");
    assert_eq!(multi.folder, "~/work/apps");
    let (_, cx) = open_rows(cx, "New project", multi.rows());
    assert_spoken(cx, &multi.rows());
    assert!(!seen(cx, "Git repository: fieldnotes"));
}

#[gpui::test]
fn suggest_repeat_feedback(cx: &mut TestAppContext) {
    let mut feedback = Feedback::default();
    feedback.correct("use sentence case");
    assert_eq!(feedback.proposal(), None);
    feedback.correct("use sentence case");
    let proposal = feedback.proposal().unwrap_or_default();
    let labels: Vec<_> = proposal.iter().map(|row| row.label.as_str()).collect();
    assert_eq!(
        labels,
        ["Proposed rule", "Evidence", "Scope", "Approval", "Undo"]
    );
    feedback.dismissed = true;
    assert_eq!(feedback.proposal(), None);
    let (_, cx) = open_rows(cx, "Remember this?", proposal.clone());
    assert_spoken(cx, &proposal);
}
