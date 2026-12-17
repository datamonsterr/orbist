#[derive(Clone, Copy, Debug)]
pub struct DecisionCard<'a> {
    pub id: &'a str,
    pub task_id: &'a str,
    pub created_at: u64,
    pub urgent: bool,
    pub pending: bool,
    pub actionable: bool,
}

#[must_use]
pub fn decision_order<'a>(
    cards: &[DecisionCard<'a>],
    authorized_and_visible: impl Fn(&str) -> bool,
) -> Vec<&'a str> {
    orbist_trace::skip!(
        "decision_order is a pure decision or conversion and the caller records the outcome"
    );
    let mut pending: Vec<_> = cards
        .iter()
        .filter(|card| card.pending && card.actionable && authorized_and_visible(card.task_id))
        .collect();
    pending.sort_by_key(|card| (!card.urgent, card.created_at, card.id));
    pending.into_iter().map(|card| card.id).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Navigation {
    Next,
    Previous,
    AfterResolve,
}

#[must_use]
pub fn select<'a>(
    order: &[&'a str],
    current: Option<&str>,
    navigation: Navigation,
) -> Option<&'a str> {
    orbist_trace::skip!(
        "select is a pure decision or conversion and the caller records the outcome"
    );
    let index = order.iter().position(|&id| Some(id) == current);
    match (navigation, index) {
        (Navigation::Next, Some(i)) => order.get(i + 1).or_else(|| order.first()),
        (Navigation::Previous, i) => i.and_then(|i| order[..i].last()).or_else(|| order.last()),
        (Navigation::AfterResolve, Some(i)) => order.get(i + 1).or_else(|| order[..i].last()),
        (_, None) => order.first(),
    }
    .copied()
}

#[cfg(test)]
mod tests {
    use super::{DecisionCard, Navigation::*, decision_order, select};

    fn card(id: &str, created_at: u64) -> DecisionCard<'_> {
        DecisionCard {
            id,
            task_id: "visible",
            created_at,
            urgent: false,
            pending: true,
            actionable: true,
        }
    }

    #[test]
    fn oldest_first_with_id_tie_break_preserves_input() {
        let cards = [card("z", 2), card("b", 1), card("a", 1)];
        assert_eq!(decision_order(&cards, |_| true), ["a", "b", "z"]);
        assert_eq!(cards.map(|c| c.id), ["z", "b", "a"]);
    }

    #[test]
    fn urgency_then_age_then_id_across_pending_kinds() {
        let urgent = |id, age| DecisionCard {
            urgent: true,
            ..card(id, age)
        };
        let cards = [
            card("merge", 1),
            urgent("consent", 3),
            urgent("attention", 3),
            urgent("approval", 2),
            card("question", 1),
        ];
        assert_eq!(
            decision_order(&cards, |_| true),
            ["approval", "attention", "consent", "merge", "question"]
        );
    }

    #[test]
    fn only_visible_pending_actions_compete_for_priority() {
        let urgent = DecisionCard {
            urgent: true,
            ..card("urgent", 2)
        };
        let cards = [
            card("normal", 1),
            DecisionCard {
                task_id: "hidden",
                id: "hidden",
                ..urgent
            },
            DecisionCard {
                pending: false,
                id: "closed",
                ..urgent
            },
            DecisionCard {
                actionable: false,
                id: "report",
                ..urgent
            },
            urgent,
        ];
        let order = decision_order(&cards, |task| task == "visible");
        assert_eq!(order, ["urgent", "normal"]);
        assert_eq!(select(&order, Some("hidden"), Next), Some("urgent"));
        assert_eq!(decision_order(&cards, |_| false), Vec::<&str>::new());
    }

    #[test]
    fn keyboard_wraps_in_both_directions() {
        let ids = ["a", "b", "c"];
        assert_eq!(select(&ids, None, Next), Some("a"));
        assert_eq!(select(&ids, None, Previous), Some("c"));
        assert_eq!(select(&ids, Some("b"), Next), Some("c"));
        assert_eq!(select(&ids, Some("b"), Previous), Some("a"));
        assert_eq!(select(&ids, Some("c"), Next), Some("a"));
        assert_eq!(select(&ids, Some("a"), Previous), Some("c"));
        for direction in [Next, Previous, AfterResolve] {
            assert_eq!(select(&[], None, direction), None);
        }
    }

    #[test]
    fn resolving_advances_or_falls_back_to_last_remaining_card() {
        let ids = ["a", "b", "c"];
        assert_eq!(select(&ids, Some("b"), AfterResolve), Some("c"));
        assert_eq!(select(&ids, Some("c"), AfterResolve), Some("b"));
        assert_eq!(select(&ids, Some("gone"), AfterResolve), Some("a"));
        assert_eq!(select(&["a"], Some("a"), AfterResolve), None);
    }
}
