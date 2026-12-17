//! Rank execution environments before selecting a particular worker.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    Device,
    Cloud,
}

#[must_use]
pub fn recommend(task: &str) -> Placement {
    orbist_trace::skip!("Placement advice runs while editing a private draft");
    let task = task.to_lowercase();
    if task.trim().is_empty()
        || [
            "cache",
            "gpu",
            "heavy",
            "dependency",
            "dependencies",
            "sign in",
            "login",
            "local",
            "tool",
            "ask me",
            "approval",
            "interactive",
            "decide",
            "secret",
        ]
        .iter()
        .any(|need| task.contains(need))
    {
        Placement::Device
    } else {
        Placement::Cloud
    }
}

#[test]
fn independent_work_can_leave_the_device() {
    assert!(recommend("Update README") == Placement::Cloud);
    assert!(recommend("Build with local GPU cache") == Placement::Device);
}
