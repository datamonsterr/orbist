const APP_ICON: &str = include_str!("../assets/brand/app-icon.svg");
const SMALL_ICON: &str = include_str!("../assets/brand/app-icon-small.svg");
const TRAY: &str = include_str!("../assets/brand/tray-template.svg");
const WORDMARK: &str = include_str!("../assets/brand/wordmark.svg");

fn colours(svg: &str) -> Vec<&str> {
    let mut found: Vec<_> = svg
        .split('"')
        .filter(|part| part.starts_with('#'))
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

#[test]
fn app_icon_drops_the_inner_ring_and_thickens_when_small() {
    let inner_ring = "r=\"15\" fill=\"none\"";
    assert!(APP_ICON.contains(inner_ring));
    assert!(!SMALL_ICON.contains(inner_ring));
    assert!(APP_ICON.contains("stroke-width=\"2.6\""));
    assert!(SMALL_ICON.contains("stroke-width=\"7\""));
    for icon in [APP_ICON, SMALL_ICON] {
        assert!(icon.contains("rx=\"27\""));
        assert!(icon.contains("rotate(-20 60 60)"));
    }
}

#[test]
fn tray_template_is_one_colour() {
    assert_eq!(colours(TRAY), ["#000000"]);
    assert!(!TRAY.contains("Gradient"));
}

#[test]
fn wordmark_is_lowercase_light_space_grotesk() {
    assert!(WORDMARK.contains(">orbist</text>"));
    assert!(WORDMARK.contains("font-family=\"Space Grotesk\""));
    assert!(WORDMARK.contains("font-weight=\"300\""));
    assert!(WORDMARK.contains("letter-spacing=\"-2.24\""));
}
