use super::*;

fn ids(changes: &[CardChange<&str>]) -> Vec<String> {
    changes
        .iter()
        .map(|c| match c {
            CardChange::Changed { id, card_seq, .. } => format!("+{id}@{card_seq}"),
            CardChange::Removed { id, card_seq } => format!("-{id}@{card_seq}"),
        })
        .collect()
}

fn live(p: &mut MachineCards<&'static str>, cards: &[(&str, u64)]) {
    for (id, seq) in cards {
        p.changed((*id).into(), *seq, "t");
    }
    p.caught_up(
        String::from("remote-1"),
        cards.iter().map(|c| c.1).max().unwrap_or(0),
    );
}

#[test]
fn cards_are_renumbered_and_caught_up_by_range() -> Result<(), ring::error::Unspecified> {
    let mut p = MachineCards::new()?;
    live(&mut p, &[("a", 10), ("b", 11), ("c", 12)]);
    assert_eq!(p.seq(), 3);
    let g = *p.generation();
    assert_eq!(p.changed("a".into(), 9, "old").len(), 0);
    assert_eq!(p.changed("a".into(), 10, "t").len(), 0);
    assert_eq!(ids(&p.changed("b".into(), 20, "b2")), ["+b@4"]);
    assert_eq!(ids(&p.removed(String::from("a"), 21)), ["-a@5"]);
    assert_eq!(
        p.catch_up(&g, 3).as_deref().map(ids),
        Ok(vec!["+b@4".into(), "-a@5".into()])
    );
    assert_eq!(
        p.catch_up(&g, 0).as_deref().map(ids),
        Ok(vec!["+c@3".into(), "+b@4".into(), "-a@5".into()])
    );
    assert_eq!(p.catch_up(&g, 5), Ok(vec![]));
    assert_eq!(
        p.resume_from(),
        Some((String::from("remote-1"), 12)),
        "the last caught_up cursor, never the newest live seq"
    );
    Ok(())
}

#[test]
fn a_machine_that_changed_epoch_replays_and_only_the_differences_go_out()
-> Result<(), ring::error::Unspecified> {
    let mut p = MachineCards::new()?;
    live(&mut p, &[("a", 10), ("b", 11), ("c", 12)]);
    let g = *p.generation();
    p.reset(String::from("remote-2"));
    assert_eq!(p.changed("a".into(), 1, "t").len(), 0);
    assert_eq!(p.changed("b".into(), 2, "b changed").len(), 0);
    assert_eq!(p.changed("d".into(), 3, "t").len(), 0);
    let out = p.caught_up(String::from("remote-2"), 3);
    assert_eq!(ids(&out), ["-c@4", "+b@5", "+d@6"]);
    assert_eq!(
        p.catch_up(&g, 3).as_deref().map(ids),
        Ok(vec!["-c@4".into(), "+b@5".into(), "+d@6".into()])
    );
    assert_eq!(p.resume_from(), Some((String::from("remote-2"), 3)));
    assert_eq!(p.changed("a".into(), 1, "t").len(), 0);
    assert_eq!(ids(&p.changed("a".into(), 4, "a2")), ["+a@7"]);
    Ok(())
}

#[test]
fn another_generation_a_cursor_ahead_or_one_older_than_the_kept_removals_is_unservable()
-> Result<(), ring::error::Unspecified> {
    let mut p = MachineCards::new()?;
    live(&mut p, &[("a", 1)]);
    let g = *p.generation();
    let mut other = g;
    other[0] ^= 1;
    assert_eq!(p.catch_up(&other, 0), Err(Unservable));
    assert_eq!(p.catch_up(&g, 99), Err(Unservable));
    for i in 0..=MAX_REMOVALS as u64 {
        let id = format!("t{i}");
        p.changed(id.clone(), 10 + 2 * i, "t");
        p.removed(id, 11 + 2 * i);
    }
    assert_eq!(
        p.catch_up(&g, 0),
        Err(Unservable),
        "the oldest removals were dropped"
    );
    let recent = p.seq() - 10;
    assert!(p.catch_up(&g, recent).is_ok());
    Ok(())
}

#[test]
fn a_replay_cut_short_is_dropped_and_the_next_link_replays_in_full()
-> Result<(), ring::error::Unspecified> {
    let mut p = MachineCards::new()?;
    live(&mut p, &[("a", 10), ("b", 11), ("c", 12)]);
    let g = *p.generation();
    p.reset(String::from("remote-2"));
    p.changed("a".into(), 1, "t");
    p.disconnected();
    assert_eq!(
        p.resume_from(),
        None,
        "no cursor to resume from: replay in full"
    );
    assert_eq!(
        p.cards().len(),
        3,
        "nothing committed from the partial replay"
    );
    p.begin_replay();
    for (id, seq) in [("a", 1), ("b", 2), ("c", 3)] {
        p.changed(id.into(), seq, "t");
    }
    assert_eq!(p.caught_up(String::from("remote-2"), 3).len(), 0);
    assert_eq!(p.cards().len(), 3);
    assert_eq!(p.catch_up(&g, 3), Ok(vec![]));
    Ok(())
}

#[test]
fn after_an_epoch_mismatch_every_frame_is_ignored_until_a_new_replay()
-> Result<(), ring::error::Unspecified> {
    let mut p = MachineCards::new()?;
    live(&mut p, &[("a", 10)]);
    p.reset(String::from("remote-2"));
    p.changed("b".into(), 1, "t");
    assert_eq!(p.caught_up(String::from("remote-3"), 1).len(), 0);
    assert!(p.needs_replay());
    assert!(
        p.changed("c".into(), 20, "t").is_empty(),
        "past the high-water mark, still ignored"
    );
    assert_eq!(p.caught_up(String::from("remote-3"), 20).len(), 0);
    assert_eq!(p.resume_from(), None);
    assert_eq!(p.cards().len(), 1);
    p.begin_replay();
    p.changed("a".into(), 1, "t");
    p.caught_up(String::from("remote-3"), 1);
    assert!(!p.needs_replay());
    assert_eq!(p.resume_from(), Some((String::from("remote-3"), 1)));
    Ok(())
}

#[test]
fn a_thread_removed_inside_a_replay_stays_removed() -> Result<(), ring::error::Unspecified> {
    let mut p = MachineCards::new()?;
    p.begin_replay();
    p.changed("a".into(), 1, "t");
    p.removed(String::from("a"), 2);
    p.caught_up(String::from("r"), 2);
    assert_eq!(p.cards().len(), 0);
    assert!(
        p.changed("a".into(), 1, "t").is_empty(),
        "a repeated card from before the removal"
    );
    assert_eq!(p.cards().len(), 0);
    Ok(())
}

#[test]
fn a_card_overtaken_by_another_threads_newer_card_still_applies_and_resume_does_not_skip_it()
-> Result<(), ring::error::Unspecified> {
    let mut p = MachineCards::new()?;
    live(&mut p, &[("a", 5), ("b", 6)]);
    assert_eq!(ids(&p.changed("b".into(), 10, "b2")), ["+b@3"]);
    assert_eq!(ids(&p.changed("a".into(), 9, "a2")), ["+a@4"]);
    assert_eq!(p.resume_from(), Some((String::from("remote-1"), 6)));
    assert_eq!(p.changed("a".into(), 9, "a2").len(), 0);
    assert_eq!(p.changed("b".into(), 10, "b2").len(), 0);
    Ok(())
}

#[test]
fn a_late_card_of_a_thread_the_replay_no_longer_has_stays_out()
-> Result<(), ring::error::Unspecified> {
    let mut p = MachineCards::new()?;
    live(&mut p, &[("x", 9), ("y", 10)]);
    p.begin_replay();
    p.changed("y".into(), 10, "t");
    assert_eq!(ids(&p.caught_up(String::from("remote-1"), 11)), ["-x@3"]);
    assert!(
        p.changed("x".into(), 8, "t").is_empty(),
        "x was gone at the replay's cursor"
    );
    assert_eq!(p.cards().len(), 1);
    let mut q = MachineCards::new()?;
    q.reset(String::from("e"));
    q.changed("y".into(), 10, "t");
    q.caught_up(String::from("e"), 11);
    assert_eq!(q.changed("x".into(), 5, "t").len(), 0);
    assert_eq!(q.cards().len(), 1);
    assert_eq!(ids(&q.changed("x".into(), 12, "t")).len(), 1);
    Ok(())
}

#[test]
fn a_same_seq_republish_replaces_the_held_card() -> Result<(), ring::error::Unspecified> {
    let mut p = MachineCards::new()?;
    live(&mut p, &[("a", 10)]);
    assert!(
        p.changed("a".into(), 10, "t").is_empty(),
        "an identical repeat changes nothing"
    );
    let out = p.changed("a".into(), 10, "fenced");
    assert_eq!(ids(&out), ["+a@2"]);
    assert_eq!(p.cards()["a"], "fenced");
    assert!(
        p.changed("a".into(), 9, "older").is_empty(),
        "an older seq is still refused"
    );
    p.begin_replay();
    assert_eq!(p.changed("a".into(), 10, "staged").len(), 0);
    assert_eq!(p.changed("a".into(), 10, "staged again").len(), 0);
    let out = p.caught_up(String::from("remote-1"), 10);
    assert_eq!(ids(&out), ["+a@3"]);
    assert_eq!(p.cards()["a"], "staged again");
    Ok(())
}

#[test]
fn dropped_removals_still_refuse_stale_cards() -> Result<(), ring::error::Unspecified> {
    let mut p = MachineCards::new()?;
    for i in 0..=MAX_REMOVALS {
        p.removed(format!("x{i}"), 2);
    }
    assert_eq!(p.fences.last.len(), MAX_REMOVALS);
    assert_eq!(p.changed("x0".into(), 1, "old").len(), 0);
    assert_eq!(ids(&p.changed("x0".into(), 3, "new")), ["+x0@1"]);
    Ok(())
}

#[test]
fn full_snapshot_rejects_rollback_and_duplicates_before_replacing_cards()
-> Result<(), ring::error::Unspecified> {
    let mut cards = MachineCards::new()?;
    let generation = *cards.generation();
    let initial = cards.snapshot("one".into(), 9, [("a".into(), "pending")]);
    assert_eq!(initial.as_deref().map(ids), Ok(vec!["+a@1".into()]));
    let same = cards.snapshot("one".into(), 9, [("a".into(), "pending")]);
    assert_eq!(same, Ok(Vec::new()));
    assert_eq!(cards.seq(), 1);
    assert_eq!(cards.snapshot("one".into(), 8, []), Err(Unservable));
    assert_eq!(cards.snapshot(String::new(), 10, []), Err(Unservable));
    assert_eq!(
        cards.snapshot("two".into(), 1, [(String::new(), "bad")]),
        Err(Unservable)
    );
    assert_eq!(
        cards.snapshot("two".into(), 1, [("b".into(), "one"), ("b".into(), "two")]),
        Err(Unservable)
    );
    assert_eq!(cards.cards()["a"], "pending");
    assert_eq!(cards.resume_from(), Some(("one".into(), 9)));
    cards.disconnected();
    assert_eq!(cards.generation(), &generation);
    assert_eq!(cards.cards()["a"], "pending");
    let replaced = cards.snapshot("two".into(), 1, [("b".into(), "new")]);
    assert_eq!(
        replaced.as_deref().map(ids),
        Ok(vec!["-a@2".into(), "+b@3".into()])
    );
    assert_eq!(
        cards.catch_up(&generation, 1).as_deref().map(ids),
        Ok(vec!["-a@2".into(), "+b@3".into()])
    );
    assert_eq!(cards.ordered_cards(), vec![(3, &"new")]);
    Ok(())
}
