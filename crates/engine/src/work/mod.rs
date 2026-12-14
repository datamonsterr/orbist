mod intake;

use orbist_domain::projects::NavigationTarget;

pub use intake::{
    Receipt, SubmitError, Task, Turn, TurnKind, Unusable, draft, history, submit, tasks,
};

pub(crate) fn target_key(target: NavigationTarget) -> String {
    match target {
        NavigationTarget::Global => "global".to_owned(),
        NavigationTarget::Project(project) => format!("project/{}", project.0),
    }
}
