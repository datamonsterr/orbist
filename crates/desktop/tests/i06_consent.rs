mod common;

use common::{assert_spoken, open_cards, press, primary_key};
use gpui::TestAppContext;
use orbist_desktop::card::{Card, Chip, Hotkey, primary, secondary};
use orbist_desktop::flows::{Capability, Sandbox, Sharing, SharingState};

#[gpui::test]
fn disclose_sharing(cx: &mut TestAppContext) {
    let mut sharing = Sharing::default();
    assert!(!sharing.send());
    sharing.preview();
    sharing.decline();
    assert!(!sharing.send());
    assert_eq!(sharing.sent, 0);
    sharing.approve();
    assert_eq!(
        sharing.state,
        SharingState::Off,
        "approval needs the preview"
    );
    sharing.preview();
    sharing.approve();
    assert!(sharing.send());
    sharing.disable();
    assert!(!sharing.send());
    assert_eq!(sharing.sent, 1);
    let card = Card::new("sharing", Chip::Secrets, "Share diagnostics?", "Settings")
        .rows("What would leave this computer", Sharing::payload())
        .action(primary("Share"))
        .action(secondary("Not now", Hotkey::Escape));
    let (_, cx) = open_cards(cx, vec![card]);
    assert_spoken(cx, &Sharing::payload());
}

#[gpui::test]
fn contain_prototype_actions(cx: &mut TestAppContext) {
    let mut sandbox = Sandbox::new(&["set speed"]);
    assert!(!sandbox.request(Capability::Approve, "set speed"));
    assert!(!sandbox.request(Capability::CardAction, "approve itself"));
    assert_eq!(sandbox.ran.len(), 0);
    let (shell, cx) = open_cards(cx, vec![orbist_desktop::cases::prototype()]);
    press(cx, &primary_key("9"));
    assert!(shell.read_with(cx, |shell, _| shell.deck().answer("prototype").is_none()));
}
