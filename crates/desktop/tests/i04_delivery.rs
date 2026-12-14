mod common;

use common::{assert_spoken, open_rows, seen};
use gpui::TestAppContext;
use orbist_desktop::flows::Project;

#[gpui::test]
fn setup_project_types(cx: &mut TestAppContext) {
    let mut none = Project::new("~/work/fieldnotes", "Make notes searchable", &[]);
    none.rename("Field research");
    none.tag("research");
    none.tag("research");
    assert_eq!(none.tags, ["research"]);
    assert_eq!(none.name, "Field research");
    assert!(none.rows().iter().all(|row| row.label != "Delivery target"));
    let one = Project::new("~/work/orbist", "Ship the desktop", &["orbist"]);
    assert_eq!(
        one.rows()
            .iter()
            .filter(|row| row.label == "Delivery target")
            .count(),
        1
    );
    let multi = Project::new("~/work/apps", "Two apps, one goal", &["ios", "web"]);
    assert_eq!(
        multi
            .rows()
            .iter()
            .filter(|row| row.label == "Delivery target")
            .count(),
        2
    );
    let (_, cx) = open_rows(cx, "Project", multi.rows());
    assert_spoken(cx, &multi.rows());
    assert!(!seen(cx, "Delivery target: Field research"));
}
