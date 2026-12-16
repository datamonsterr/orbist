use std::collections::{HashMap, HashSet};

use orbist_domain::decisions::{Navigation, select};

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
    decisions: Vec<String>,
    drafts: HashMap<String, String>,
    answers: HashMap<String, Answer>,
    open_details: HashSet<(String, usize)>,
    aside: HashSet<String>,
    seen: HashSet<String>,
    size: CardSize,
    steps: HashMap<String, usize>,
}

fn decision(card: &Card) -> bool {
    orbist_trace::skip!(
        "decision is a pure decision or conversion and the caller records the outcome"
    );
    matches!(card.chip, Chip::Decision | Chip::RequiredAction)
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
        orbist_trace::skip!("Deck::position is a pure read over its arguments and records nothing");
        let visible = self.visible(cards);
        let current = self.selected.as_deref();
        let position = visible
            .iter()
            .position(|card| Some(card.id.as_str()) == current);
        if !self.decisions.is_empty()
            && position.is_none_or(|i| !decision(visible[i]))
            && current.is_some_and(|id| !self.aside.contains(id))
        {
            let remaining: HashMap<_, _> = visible
                .iter()
                .enumerate()
                .filter(|(_, card)| decision(card))
                .map(|(i, card)| (card.id.as_str(), i))
                .collect();
            let order: Vec<_> = self
                .decisions
                .iter()
                .map(String::as_str)
                .filter(|id| Some(*id) == current || remaining.contains_key(id))
                .collect();
            if let Some(next) = select(&order, current, Navigation::AfterResolve)
                && let Some(index) = remaining.get(next)
            {
                return *index;
            }
            if let Some(first) = remaining.values().min() {
                return *first;
            }
        }
        position.unwrap_or_else(|| self.index.min(visible.len().saturating_sub(1)))
    }

    #[must_use]
    pub fn current<'a>(&self, cards: &'a [Card]) -> Option<&'a Card> {
        self.visible(cards).get(self.position(cards)).copied()
    }

    pub fn select(&mut self, cards: &[Card], index: usize) {
        orbist_trace::skip!(
            "Deck::select is a pure decision or conversion and the caller records the outcome"
        );
        let visible = self.visible(cards);
        let Some(card) = visible.get(index) else {
            return;
        };
        self.decisions.clear();
        if decision(card) {
            self.decisions.extend(
                visible
                    .iter()
                    .filter(|item| decision(item))
                    .map(|item| item.id.clone()),
            );
        }
        self.index = index;
        self.selected = Some(card.id.clone());
        self.seen.insert(card.id.clone());
    }

    pub fn turn(&mut self, cards: &[Card], delta: isize) {
        orbist_trace::skip!("Moves the selection cursor in memory only");
        let visible = self.visible(cards);
        let length = visible.len();
        if matches!(delta, -1 | 1) {
            let order: Vec<_> = visible.iter().map(|card| card.id.as_str()).collect();
            let current = order.get(self.position(cards)).copied();
            let direction = if delta > 0 {
                Navigation::Next
            } else {
                Navigation::Previous
            };
            if let Some(next) = select(&order, current, direction)
                && let Some(index) = order.iter().position(|id| *id == next)
            {
                self.select(cards, index);
            }
        } else if length > 0 {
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
        orbist_trace::skip!(
            "Restores selection from the in-memory card list without any external transition"
        );
        self.aside.remove(id);
        self.decisions.clear();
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

#[cfg(test)]
mod tests {
    use super::Deck;
    use crate::card::{Card, Chip};

    fn card(id: &str, chip: Chip) -> Card {
        Card::new(id, chip, id, "task · local")
    }

    #[test]
    fn focus_advances_after_decision_resolves_and_falls_back_from_last() {
        let initial = [
            card("a", Chip::RequiredAction),
            card("b", Chip::Decision),
            card("c", Chip::Decision),
            card("done", Chip::Ended),
        ];
        let mut deck = Deck::default();
        deck.select(&initial, 1);
        assert_eq!(deck.current(&initial).map(|c| c.id.as_str()), Some("b"));

        let after_removed = [
            card("a", Chip::RequiredAction),
            card("c", Chip::Decision),
            card("done", Chip::Ended),
        ];
        assert_eq!(
            deck.current(&after_removed).map(|c| c.id.as_str()),
            Some("c")
        );

        let after_ended = [
            card("a", Chip::RequiredAction),
            card("b", Chip::Ended),
            card("c", Chip::Decision),
            card("done", Chip::Ended),
        ];
        assert_eq!(deck.current(&after_ended).map(|c| c.id.as_str()), Some("c"));

        deck.select(&initial, 2);
        let after_last_removed = [
            card("a", Chip::RequiredAction),
            card("b", Chip::Decision),
            card("done", Chip::Ended),
        ];
        assert_eq!(
            deck.current(&after_last_removed).map(|c| c.id.as_str()),
            Some("b")
        );
    }

    #[test]
    fn keyboard_navigation_wraps_and_restore_returns_focus() {
        let cards = [
            card("a", Chip::RequiredAction),
            card("b", Chip::Decision),
            card("c", Chip::Decision),
        ];
        let mut deck = Deck::default();
        deck.select(&cards, 0);
        deck.turn(&cards, -1);
        assert_eq!(deck.current(&cards).map(|c| c.id.as_str()), Some("c"));
        deck.turn(&cards, 1);
        assert_eq!(deck.current(&cards).map(|c| c.id.as_str()), Some("a"));

        deck.select(&cards, 1);
        deck.put_aside("b");
        assert_eq!(deck.current(&cards).map(|c| c.id.as_str()), Some("c"));
        deck.restore("b");
        assert_eq!(deck.current(&cards).map(|c| c.id.as_str()), Some("b"));
    }
}
