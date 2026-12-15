use orbist_engine::execution::spill::compact;
use orbist_system1::{Handle, Output, Page, SpillError, SpillStore};
struct Full;
impl SpillStore for Full {
    fn put(&mut self, _: &Output) -> Result<Handle, SpillError> {
        Err(SpillError::Storage)
    }
    fn read(&self, _: &Handle, _: u64, _: u32) -> Result<Page, SpillError> {
        Err(SpillError::Unavailable)
    }
    fn remove(&mut self, _: &Handle) -> Result<(), SpillError> {
        Err(SpillError::Storage)
    }
}
#[test]
fn keep_output_on_spill_failure() {
    let output = Output {
        stdout: b"repeat\n".repeat(300),
        stderr: vec![],
        exit: Some(0),
    };
    assert_eq!(compact(&mut Full, &output, 10, None), (output, None));
}

#[test]
fn reclaim_expired_spill_before_enforcing_quota() -> Result<(), Box<dyn std::error::Error>> {
    use orbist_engine::execution::spill::{Owner, Spills};
    let dir = tempfile::tempdir()?;
    let open = |now| {
        Spills::new(
            dir.path(),
            [5; 32],
            Owner {
                user: "u".into(),
                machine: "m".into(),
                project: "p".into(),
                session: "s".into(),
                operation: "o".into(),
                revision: 1,
            },
            now,
            now + 1,
            1800,
        )
    };
    let output = Output {
        stdout: vec![42; 1024],
        stderr: vec![],
        exit: None,
    };
    let handle = open(0).put(&output).ok();
    assert!(handle.is_some());
    assert!(open(1).put(&output).is_ok());
    assert!(!dir.path().join(handle.ok_or("missing")?.0).exists());
    Ok(())
}
