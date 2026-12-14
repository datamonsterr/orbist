pub mod projects;
pub mod recovery;
pub mod tasks;

#[derive(Debug, PartialEq, Eq)]
pub struct TaskKeySplit<'a> {
    pub project: &'a str,
    pub number: &'a str,
}

/// Splits a whole task key such as `INF-9854`, keeping the hyphen in `number`.
pub fn split_task_key(key: &str) -> Option<TaskKeySplit<'_>> {
    let (project, digits) = key.split_once('-')?;
    if !(2..=4).contains(&project.len())
        || !project
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
        || !(1..=9).contains(&digits.len())
        || !digits.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    Some(TaskKeySplit {
        project,
        number: &key[project.len()..],
    })
}
