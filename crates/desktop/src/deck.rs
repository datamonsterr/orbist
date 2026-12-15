use std::collections::{HashMap, HashSet};

use crate::card::{Card, Chip};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CardView {
    #[default]
    Stack,
    List,
    Conversation,
}

impl CardView {
    pub const ALL: [Self; 3] = [Self::List, Self::Stack, Self::Conversation];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::List => "List",
            Self::Stack => "Stack",
            Self::Conversation => "Conversation",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Choice(usize),
    Action(usize),
    Free,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CardSize {
    #[default]
    Usual,
    Wide,
    Full,
    Maximized,
}

impl CardSize {
    pub const ALL: [Self; 4] = [Self::Usual, Self::Wide, Self::Full, Self::Maximized];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Usual => "Usual",
            Self::Wide => "Wide",
            Self::Full => "Full",
            Self::Maximized => "Maximized",
        }
    }

    #[must_use]
    pub const fn width(self) -> f32 {
        match self {
            Self::Usual => 680.0,
            Self::Wide => 820.0,
            Self::Full => 1000.0,
            Self::Maximized => f32::MAX,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Deck {
    pub view: CardView,
    index: usize,
    selected: Option<String>,
    drafts: HashMap<String, String>,
    answers: HashMap<String, Answer>,
    open_details: HashSet<(String, usize)>,
    aside: HashSet<String>,
    seen: HashSet<String>,
    size: CardSize,
    steps: HashMap<String, usize>,
}

impl Deck {
    #[must_use]
    pub fn visible<'a>(&self, cards: &'a [Card]) -> Vec<&'a Card> {
        cards
            .iter()
            .filter(|card| !self.aside.contains(&card.id))
            .collect()
    }

    #[must_use]
    pub fn position(&self, cards: &[Card]) -> usize {
        let visible = self.visible(cards);
        self.selected
            .as_ref()
            .and_then(|id| visible.iter().position(|card| card.id == *id))
            .unwrap_or_else(|| self.index.min(visible.len().saturating_sub(1)))
    }

    #[must_use]
    pub fn current<'a>(&self, cards: &'a [Card]) -> Option<&'a Card> {
        self.visible(cards).get(self.position(cards)).copied()
    }

    pub fn select(&mut self, cards: &[Card], index: usize) {
        let visible = self.visible(cards);
        let Some(card) = visible.get(index) else {
            return;
        };
        self.index = index;
        self.selected = Some(card.id.clone());
        self.seen.insert(card.id.clone());
    }

    pub fn turn(&mut self, cards: &[Card], delta: isize) {
        let length = self.visible(cards).len();
        if length > 0 {
            let shift = delta.rem_euclid(length.cast_signed()).cast_unsigned();
            self.select(cards, (self.position(cards) + shift) % length);
        }
    }

    #[must_use]
    pub fn unseen(&self, cards: &[Card]) -> usize {
        let current = self.current(cards).map(|card| card.id.as_str());
        self.visible(cards)
            .into_iter()
            .filter(|card| !self.seen.contains(&card.id) && Some(card.id.as_str()) != current)
            .filter(|card| !self.inert(card))
            .count()
    }

    #[must_use]
    pub fn draft(&self, id: &str) -> &str {
        self.drafts.get(id).map_or("", String::as_str)
    }

    pub(crate) fn retain_replies(&mut self, current: impl Fn(&str) -> bool) {
        self.drafts.retain(|id, _| current(id));
        self.answers.retain(|id, _| current(id));
    }

    pub fn set_draft(&mut self, id: &str, draft: String) {
        self.drafts.insert(id.to_owned(), draft);
    }

    #[must_use]
    pub fn inert(&self, card: &Card) -> bool {
        matches!(card.chip, Chip::Ended | Chip::Past) || self.answers.contains_key(&card.id)
    }

    #[must_use]
    pub fn answer(&self, id: &str) -> Option<Answer> {
        self.answers.get(id).copied()
    }

    pub fn choose(&mut self, card: &Card, choice: usize) -> bool {
        if self.inert(card) || choice >= card.choices.len() {
            return false;
        }
        self.answers.insert(card.id.clone(), Answer::Choice(choice));
        true
    }

    pub fn act(&mut self, card: &Card, action: usize) -> bool {
        let enabled = card
            .actions
            .get(action)
            .is_some_and(|action| action.enabled);
        if self.inert(card) || !enabled {
            return false;
        }
        self.answers.insert(card.id.clone(), Answer::Action(action));
        true
    }

    pub fn reply(&mut self, card: &Card) -> bool {
        if self.inert(card) || self.draft(&card.id).trim().is_empty() {
            return false;
        }
        self.answers.insert(card.id.clone(), Answer::Free);
        true
    }

    #[must_use]
    pub fn aside_count(&self, cards: &[Card]) -> usize {
        cards
            .iter()
            .filter(|card| self.aside.contains(&card.id))
            .count()
    }

    pub fn put_all_aside(&mut self, cards: &[Card]) {
        self.aside.extend(cards.iter().map(|card| card.id.clone()));
    }

    pub fn restore_all(&mut self) {
        self.aside.clear();
    }

    pub fn put_aside(&mut self, id: &str) {
        self.aside.insert(id.to_owned());
    }

    pub fn restore(&mut self, id: &str) {
        self.aside.remove(id);
        self.selected = Some(id.to_owned());
    }

    #[must_use]
    pub fn aside(&self) -> usize {
        self.aside.len()
    }

    pub fn toggle_detail(&mut self, id: &str, detail: usize) {
        let key = (id.to_owned(), detail);
        if !self.open_details.remove(&key) {
            self.open_details.insert(key);
        }
    }

    #[must_use]
    pub fn detail_open(&self, id: &str, detail: usize) -> bool {
        self.open_details.contains(&(id.to_owned(), detail))
    }

    #[must_use]
    pub fn maximized(&self) -> bool {
        self.size == CardSize::Maximized
    }

    pub fn toggle_maximized(&mut self) {
        self.size = if self.maximized() {
            CardSize::Usual
        } else {
            CardSize::Maximized
        };
    }

    #[must_use]
    pub fn size(&self) -> CardSize {
        self.size
    }

    pub fn set_size(&mut self, size: CardSize) {
        self.size = size;
    }

    #[must_use]
    pub fn step(&self, id: &str) -> Option<usize> {
        self.steps.get(id).copied()
    }

    pub fn set_step(&mut self, id: &str, step: usize) {
        self.steps.insert(id.to_owned(), step);
    }
}
