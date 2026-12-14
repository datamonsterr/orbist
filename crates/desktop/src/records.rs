use crate::card::{Fact, fact, mask};

#[derive(Clone, Debug)]
pub struct Entry {
    pub section: &'static str,
    pub line: String,
}

#[derive(Clone, Debug, Default)]
pub struct TaskRecord {
    entries: Vec<Entry>,
    open: Option<&'static str>,
}

pub const RECORD_SECTIONS: [&str; 4] = ["Transcript", "Placement", "Progress", "Logs"];

impl TaskRecord {
    pub fn log(&mut self, section: &'static str, line: &str) {
        self.entries.push(Entry {
            section,
            line: line.to_owned(),
        });
    }

    pub fn toggle(&mut self, section: &'static str) {
        self.open = (self.open != Some(section)).then_some(section);
    }

    #[must_use]
    pub fn visible(&self) -> Vec<String> {
        self.entries
            .iter()
            .filter(|entry| Some(entry.section) == self.open)
            .map(|entry| mask(&entry.line))
            .collect()
    }

    #[must_use]
    pub fn summary(&self) -> Vec<Fact> {
        RECORD_SECTIONS
            .iter()
            .map(|section| {
                let count = self
                    .entries
                    .iter()
                    .filter(|entry| entry.section == *section)
                    .count();
                fact(section, &format!("{count} entries"))
            })
            .collect()
    }
}
