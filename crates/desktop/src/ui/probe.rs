use std::cell::{Cell, RefCell};

thread_local! {
    static LABELS: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
    static CARDS: Cell<usize> = const { Cell::new(0) };
}

pub fn record() {
    orbist_trace::skip!("Test probe that starts collecting element selectors");
    LABELS.with(|labels| *labels.borrow_mut() = Some(Vec::new()));
}

#[must_use]
pub fn take() -> Vec<String> {
    orbist_trace::skip!("Test probe that returns the collected element selectors");
    LABELS.with(|labels| labels.borrow_mut().take().unwrap_or_default())
}

pub(crate) fn note(selector: &str) {
    orbist_trace::skip!("Test probe that remembers one element selector");
    LABELS.with(|labels| {
        if let Some(labels) = labels.borrow_mut().as_mut() {
            labels.push(selector.to_owned());
        }
    });
}

pub(crate) fn card() -> Option<String> {
    orbist_trace::skip!("Test probe that names one card while recording");
    LABELS.with(|labels| labels.borrow().is_some()).then(|| {
        let next = CARDS.with(|count| {
            count.set(count.get() + 1);
            count.get()
        });
        let name = format!("card-{next}");
        note(&name);
        name
    })
}

pub(crate) fn text(text: &str) -> Option<String> {
    orbist_trace::skip!("Test probe that names one piece of text while recording");
    LABELS.with(|labels| labels.borrow().is_some()).then(|| {
        let name = format!("text:{text}");
        note(&name);
        name
    })
}

pub(crate) fn glyph(name: &str) -> Option<String> {
    orbist_trace::skip!("Test probe that names one row icon while recording");
    LABELS.with(|labels| labels.borrow().is_some()).then(|| {
        let next = CARDS.with(|count| {
            count.set(count.get() + 1);
            count.get()
        });
        let name = format!("glyph:{name}#{next}");
        note(&name);
        name
    })
}
