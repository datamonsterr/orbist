#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Judged<'a> {
    pub id: &'a str,
    pub fresh: bool,
}

#[must_use]
pub fn residual<'a>(
    tied: &[&'a str],
    remembered: Option<&str>,
    ask: impl FnOnce(&[&'a str]) -> Option<String>,
) -> Option<Judged<'a>> {
    let first = *tied.first()?;
    let among = |wanted: &str| tied.iter().copied().find(|choice| *choice == wanted);
    let judged = |id, fresh| Some(Judged { id, fresh });
    if tied.len() == 1 {
        return judged(first, false);
    }
    if let Some(known) = remembered.and_then(among) {
        return judged(known, false);
    }
    match ask(tied).as_deref().and_then(among) {
        Some(chosen) => judged(chosen, true),
        None => judged(first, false),
    }
}
