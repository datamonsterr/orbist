use orbist_fleet::{Coordinator, Durable, ReplicaError};

use super::setting;
use crate::work::grants;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Personal,
    Worker,
    Restricted,
}

impl Profile {
    fn named(name: &str) -> Self {
        match name {
            "Personal" => Self::Personal,
            "Worker" => Self::Worker,
            _ => Self::Restricted,
        }
    }
}

pub fn payload(
    journal: &impl Durable,
    home: &Coordinator,
    device: &str,
    task: &str,
) -> Result<Vec<String>, ReplicaError> {
    let Some(name) = setting(journal, device)?.value else {
        return Ok(Vec::new());
    };
    let subjects: &[&str] = match Profile::named(&name) {
        Profile::Personal => &["personal", task, device],
        Profile::Worker => &[task, device],
        Profile::Restricted => &[device],
    };
    let mut fields = Vec::new();
    for subject in subjects {
        fields.extend(grants(home, subject)?);
    }
    Ok(fields)
}
