use anyhow::anyhow;
use orbist_protocol::{CardKind, CardView};
use orbist_remote::cards::{CardChange, MachineCards, Unservable};

use crate::card::{Card, Chip, Hotkey, primary, secondary};

fn localized_lead(row: &CardView) -> Option<String> {
    orbist_trace::skip!("Formats known engine card messages without changing the wire data");
    if row.kind == CardKind::Attention
        && row.id.starts_with("rewind/")
        && let Some(runs) = row
            .lead
            .strip_prefix("Checkout busy. In use by ")
            .and_then(|rest| {
                rest.strip_suffix(". Rewind the conversation only? Files will stay unchanged.")
            })
    {
        return Some(tr!(
            "Checkout busy. In use by {runs}. Rewind the conversation only? Files will stay unchanged.",
            runs = runs
        ));
    }
    if row.kind == CardKind::Evidence
        && row.id.starts_with("recovered/")
        && let Some(path) = row.lead.strip_prefix("Checkpoint restored separately to ")
    {
        return Some(tr!("Checkpoint restored separately to {path}", path = path));
    }
    if row.kind == CardKind::Attention
        && row.id.starts_with("effect/")
        && let Some(action) = row
            .lead
            .strip_prefix("Uncertain outcome for ")
            .and_then(|rest| {
                rest.strip_suffix(
                    ". Work is held. Reconcile to check the result without repeating the action.",
                )
            })
    {
        return Some(tr!(
            "Uncertain outcome for {action}. Work is held. Reconcile to check the result without repeating the action.",
            action = action
        ));
    }
    None
}

pub(super) fn render(row: &CardView, title: &str, byline: &str) -> Card {
    orbist_trace::skip!("Pure card presentation; decisions are traced on submission");
    let card = |chip| {
        Card::new(&row.id, chip, title, byline)
            .lead(localized_lead(row).as_deref().unwrap_or(&row.lead))
            .task(&row.task)
            .risk(row.risk.as_deref())
            .command(row.command.as_deref())
    };
    match row.kind {
        CardKind::Question => card(Chip::Decision)
            .action(primary("Answer"))
            .action(secondary("Not now", Hotkey::Primary("shift-m"))),
        CardKind::Approval => {
            let mut approval = card(Chip::RequiredAction).action(primary("Allow once"));
            if !matches!(row.risk.as_deref(), Some("secrets" | "network")) {
                approval =
                    approval.action(secondary("Always for this project", Hotkey::Primary("2")));
            }
            approval.action(secondary("Deny", Hotkey::Primary("shift-m")))
        }
        CardKind::Merge if row.id.starts_with("delivery/") => {
            let action = row.update.rsplit(':').next().unwrap_or_default();
            let mut result = card(Chip::Merge).action(primary(action));
            if !matches!(action, "Deploy" | "Merge") {
                result = result.action(secondary("Review before merge", Hotkey::None));
            }
            result.action(secondary("Cancel delivery", Hotkey::None))
        }
        CardKind::Merge => card(Chip::Merge).action(primary("Acknowledge")),
        CardKind::Attention if row.id.starts_with("rewind/") => {
            card(Chip::Attention).action(primary("Rewind conversation only"))
        }
        CardKind::Attention if row.id.starts_with("effect/") => {
            card(Chip::Attention).action(primary("Reconcile"))
        }
        CardKind::Attention if row.id.starts_with("checkpoint/") => {
            card(Chip::Attention).action(primary("Retry"))
        }
        CardKind::Attention | CardKind::Drift => {
            card(Chip::Attention).action(primary("Acknowledge"))
        }
        CardKind::Consent => card(Chip::Secrets).action(primary("Acknowledge")),
        CardKind::Evidence | CardKind::WhatsNew => card(Chip::Note).action(primary("Dismiss")),
        CardKind::Outcome => card(Chip::Note)
            .action(primary("Pin to canvas"))
            .action(secondary("Dismiss", Hotkey::Primary("shift-m"))),
        CardKind::Unknown => card(Chip::Note),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CardCursor {
    pub generation: [u8; 16],
    pub seq: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceCursor {
    pub epoch: String,
    pub seq: u64,
}

pub struct CardProjection {
    projection: MachineCards<CardView>,
    connection_epoch: u64,
    source_seq: u64,
}

impl CardProjection {
    pub fn new() -> anyhow::Result<Self> {
        orbist_trace::skip!(
            "CardProjection::new only builds an in-memory value and no transition happens"
        );
        let projection =
            MachineCards::new().map_err(|_| anyhow!("cannot initialize card projection"))?;
        Ok(Self {
            projection,
            connection_epoch: 1,
            source_seq: 0,
        })
    }

    #[must_use]
    pub fn cursor(&self) -> CardCursor {
        orbist_trace::skip!(
            "CardProjection::cursor is a pure read over its arguments and records nothing"
        );
        CardCursor {
            generation: *self.projection.generation(),
            seq: self.projection.seq(),
        }
    }

    #[must_use]
    pub fn resume_from(&self) -> Option<SourceCursor> {
        orbist_trace::skip!(
            "CardProjection::resume_from is a pure read over its arguments and records nothing"
        );
        self.projection
            .resume_from()
            .map(|(epoch, seq)| SourceCursor { epoch, seq })
    }

    #[must_use]
    pub fn needs_replay(&self) -> bool {
        orbist_trace::skip!(
            "CardProjection::needs_replay is a pure read over its arguments and records nothing"
        );
        self.projection.needs_replay()
    }

    #[must_use]
    pub fn cards(&self) -> Vec<(u64, CardView)> {
        orbist_trace::skip!(
            "CardProjection::cards is a pure read over its arguments and records nothing"
        );
        self.projection
            .ordered_cards()
            .into_iter()
            .map(|(seq, card)| (seq, card.clone()))
            .collect()
    }

    pub fn catch_up(&self, cursor: &CardCursor) -> Result<Vec<CardChange<CardView>>, Unservable> {
        orbist_trace::skip!("Per-event catch-up step in the projection that runs on every sync");
        self.projection.catch_up(&cursor.generation, cursor.seq)
    }

    pub fn disconnected(&mut self) {
        orbist_trace::skip!(
            "Flags the projection as disconnected; the link traces the loss that triggers it"
        );
        self.projection.disconnected();
    }

    pub fn reconnect(&mut self) {
        orbist_trace::event!("desktop.cards_reconnect");
        self.connection_epoch = self.connection_epoch.saturating_add(1);
        self.source_seq = 0;
        self.projection.disconnected();
    }

    pub fn sync_view(
        &mut self,
        cards: &[CardView],
    ) -> Result<Vec<CardChange<CardView>>, Unservable> {
        orbist_trace::skip!("Per-view sync into the projection that runs on every refresh");
        let next_seq = self.source_seq.saturating_add(1);
        let epoch = format!("connection-{}", self.connection_epoch);
        let changes = self.projection.snapshot(
            epoch,
            next_seq,
            cards.iter().cloned().map(|card| (card.id.clone(), card)),
        )?;
        self.source_seq = next_seq;
        Ok(changes)
    }

    pub fn apply_snapshot(
        &mut self,
        cursor: SourceCursor,
        cards: impl IntoIterator<Item = CardView>,
    ) -> Result<Vec<CardChange<CardView>>, Unservable> {
        orbist_trace::skip!("Per-snapshot merge into the local projection that runs on every sync");
        self.projection.snapshot(
            cursor.epoch,
            cursor.seq,
            cards.into_iter().map(|card| (card.id.clone(), card)),
        )
    }

    pub fn begin_replay(&mut self) {
        orbist_trace::skip!(
            "Marks the projection for replay; the link traces the reconnect that causes it"
        );
        self.projection.begin_replay();
    }

    pub fn reset(&mut self, epoch: String) {
        orbist_trace::skip!(
            "Epoch reset of the local projection; the reconnect event covers its cause"
        );
        self.projection.reset(epoch);
    }

    pub fn changed(&mut self, seq: u64, card: CardView) -> Vec<CardChange<CardView>> {
        orbist_trace::skip!("Per-card change applied to the projection on every sync");
        self.projection.changed(card.id.clone(), seq, card)
    }

    pub fn removed(&mut self, id: String, seq: u64) -> Vec<CardChange<CardView>> {
        orbist_trace::skip!(
            "CardProjection::removed is a storage helper and its caller records the resulting transition"
        );
        self.projection.removed(id, seq)
    }

    pub fn caught_up(&mut self, cursor: SourceCursor) -> Vec<CardChange<CardView>> {
        orbist_trace::skip!(
            "CardProjection::caught_up is a pure read over its arguments and records nothing"
        );
        self.projection.caught_up(cursor.epoch, cursor.seq)
    }
}

#[cfg(test)]
mod tests {
    use orbist_protocol::{CardKind, CardView};
    use orbist_remote::cards::{CardChange, Unservable};

    use super::{CardCursor, CardProjection, SourceCursor};

    fn card(id: &str, task: &str, kind: CardKind, lead: &str) -> CardView {
        CardView {
            id: id.to_owned(),
            task: task.to_owned(),
            kind,
            lead: lead.to_owned(),
            update: lead.to_owned(),
            risk: None,
            command: None,
        }
    }

    #[test]
    fn restore_cards_preserve_values() {
        let lead = "Checkout busy. In use by Ana, 李. Rewind the conversation only? Files will stay unchanged.";
        let mut row = card("rewind/2/t", "t", CardKind::Attention, lead);
        let view = super::render(&row, "", "");
        assert_eq!(super::localized_lead(&row).as_ref(), Some(&view.lead));
        assert_eq!(
            view.lead,
            tr!(
                "Checkout busy. In use by {runs}. Rewind the conversation only? Files will stay unchanged.",
                runs = "Ana, 李"
            )
        );
        assert_eq!(
            view.action_label(&view.actions[0]),
            tr!("Rewind conversation only")
        );
        assert_eq!(view.actions[0].label, "Rewind conversation only");
        row.id = "other/t".into();
        assert_eq!(super::localized_lead(&row), None);
        let copy = card(
            "recovered/t",
            "t",
            CardKind::Evidence,
            "Checkpoint restored separately to /a b/{path}",
        );
        assert_eq!(
            super::localized_lead(&copy),
            Some(tr!(
                "Checkpoint restored separately to {path}",
                path = "/a b/{path}"
            ))
        );
    }

    #[test]
    fn unknown_card_is_a_read_only_note() -> anyhow::Result<()> {
        let row = serde_json::from_value(serde_json::json!({
            "id":"c", "task":"t", "kind":"outcome", "card_kind":"future",
            "lead":"Readable", "update":"u", "actions":["Allow once"]
        }))?;
        let note = super::render(&row, "Task", "Here");
        assert_eq!(note.chip, crate::card::Chip::Note);
        assert_eq!(note.lead, "Readable");
        assert_eq!(note.actions, Vec::<crate::card::Action>::new());
        Ok(())
    }

    #[test]
    fn reconnect_preserves_generation_and_diffs_without_clearing_board() -> anyhow::Result<()> {
        let mut projection = CardProjection::new()?;
        assert!(projection.needs_replay());
        let first = card("t1", "t1", CardKind::Question, "Which host?");
        let changes = projection.sync_view(std::slice::from_ref(&first))?;
        assert_eq!(changes.len(), 1);
        let before = projection.cursor();
        assert_eq!(before.seq, 1);

        projection.disconnected();
        assert_eq!(projection.cursor(), before);
        assert_eq!(projection.cards(), vec![(1, first.clone())]);

        projection.reconnect();
        assert_eq!(projection.cursor(), before);
        assert_eq!(projection.cards(), vec![(1, first.clone())]);

        let second = card("a2", "t2", CardKind::Approval, "Approve deploy?");
        let diff = projection.sync_view(&[first.clone(), second.clone()])?;
        assert_eq!(
            diff,
            vec![CardChange::Changed {
                id: "a2".to_owned(),
                card_seq: 2,
                payload: second.clone(),
            }]
        );
        let after = projection.cursor();
        assert_eq!(after.generation, before.generation);
        assert_eq!(after.seq, 2);
        assert_eq!(projection.catch_up(&before), Ok(diff));
        assert_eq!(projection.cards(), vec![(1, first), (2, second)]);
        Ok(())
    }

    #[test]
    fn malformed_or_rollback_snapshots_are_refused_without_data_loss() -> anyhow::Result<()> {
        let mut projection = CardProjection::new()?;
        let initial = card("t1", "t1", CardKind::Question, "Keep me");
        projection.apply_snapshot(
            SourceCursor {
                epoch: "host-a".to_owned(),
                seq: 5,
            },
            [initial.clone()],
        )?;
        let saved = projection.cursor();

        assert_eq!(
            projection.apply_snapshot(
                SourceCursor {
                    epoch: "host-a".to_owned(),
                    seq: 4,
                },
                Vec::new(),
            ),
            Err(Unservable)
        );
        assert_eq!(
            projection.apply_snapshot(
                SourceCursor {
                    epoch: String::new(),
                    seq: 6,
                },
                Vec::new(),
            ),
            Err(Unservable)
        );
        assert_eq!(
            projection.sync_view(&[initial.clone(), initial.clone()]),
            Err(Unservable)
        );
        assert_eq!(
            projection.sync_view(&[card("", "t2", CardKind::Approval, "Bad")]),
            Err(Unservable)
        );
        assert_eq!(projection.cursor(), saved);
        assert_eq!(projection.cards(), vec![(1, initial)]);
        assert_eq!(
            projection.catch_up(&CardCursor {
                generation: [0; 16],
                seq: 0,
            }),
            Err(Unservable)
        );
        assert_eq!(
            projection.catch_up(&CardCursor {
                generation: saved.generation,
                seq: saved.seq + 1,
            }),
            Err(Unservable)
        );
        Ok(())
    }

    #[test]
    fn incremental_replay_and_mid_replay_disconnect_refuse_stale_frames() -> anyhow::Result<()> {
        let mut projection = CardProjection::new()?;
        let first = card("t1", "t1", CardKind::Question, "First");
        let second = card("a2", "t2", CardKind::Approval, "Second");

        projection.begin_replay();
        assert_eq!(projection.changed(1, first.clone()).len(), 0);
        assert_eq!(projection.changed(2, second.clone()).len(), 0);
        assert_eq!(projection.removed("t1".to_owned(), 3).len(), 0);
        let committed = projection.caught_up(SourceCursor {
            epoch: "e1".to_owned(),
            seq: 3,
        });
        assert_eq!(
            committed,
            vec![CardChange::Changed {
                id: "a2".to_owned(),
                card_seq: 1,
                payload: second.clone(),
            }]
        );
        assert_eq!(
            projection.resume_from(),
            Some(SourceCursor {
                epoch: "e1".to_owned(),
                seq: 3,
            })
        );

        projection.reset("e2".to_owned());
        projection.disconnected();
        assert_eq!(projection.changed(1, first).len(), 0);
        assert_eq!(
            projection
                .caught_up(SourceCursor {
                    epoch: "e2".to_owned(),
                    seq: 1,
                })
                .len(),
            0
        );
        assert_eq!(projection.cards(), vec![(1, second)]);
        Ok(())
    }
}
