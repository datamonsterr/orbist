use orbist_protocol::AttemptState;

#[must_use]
pub fn on_offer(held: Option<&AttemptState>) -> Option<AttemptState> {
    held.is_none().then_some(AttemptState::Running)
}

#[must_use]
pub fn on_withdrawal(held: Option<&AttemptState>) -> Option<AttemptState> {
    matches!(
        held,
        None | Some(AttemptState::Pending | AttemptState::Running)
    )
    .then(|| AttemptState::Failed {
        reason: "withdrawn by home".to_owned(),
    })
}
