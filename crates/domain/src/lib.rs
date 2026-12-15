pub mod decisions;
pub mod plan;
pub mod projects;
pub mod recovery;
pub mod tasks;

#[derive(Debug, PartialEq, Eq)]
pub struct TaskKeySplit<'a> {
    pub project: &'a str,
    pub number: &'a str,
}

#[must_use]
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
    let number_with_hyphen = &key[project.len()..];
    Some(TaskKeySplit {
        project,
        number: number_with_hyphen,
    })
}
