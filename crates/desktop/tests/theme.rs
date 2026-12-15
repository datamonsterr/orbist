mod common;

use common::{assert_seen, click, open_settings};
use gpui::TestAppContext;
use orbist_desktop::fixture::FixtureWorkspace;
use orbist_desktop::pages::SettingsTab;
use orbist_desktop::theme;

fn luminance(color: gpui::Hsla) -> f32 {
    let rgba = color.to_rgb();
    let linear = |part: f32| {
        if part <= 0.040_45 {
            part / 12.92
        } else {
            ((part + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(rgba.r) + 0.7152 * linear(rgba.g) + 0.0722 * linear(rgba.b)
}

fn contrast(one: gpui::Hsla, other: gpui::Hsla) -> f32 {
    let (a, b) = (luminance(one), luminance(other));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

#[test]
fn both_palettes_keep_text_readable() {
    for light in [false, true] {
        theme::set_light(light);
        for ground in [theme::void(), theme::raised(), theme::surface()] {
            assert!(
                contrast(theme::text(), ground) >= 7.0,
                "text, light {light}"
            );
            assert!(
                contrast(theme::muted(), ground) >= 4.5,
                "muted, light {light}"
            );
            assert!(
                contrast(theme::accent(), ground) >= 3.0,
                "accent, light {light}"
            );
            assert!(
                contrast(theme::ember(), ground) >= 3.0,
                "ember, light {light}"
            );
            assert!(
                contrast(theme::lava(), ground) >= 3.0,
                "lava, light {light}"
            );
        }
    }
    theme::set_light(false);
}

#[test]
fn system_follows_the_window() {
    assert!(!theme::light_for(0, true));
    assert!(theme::light_for(1, false));
    assert!(theme::light_for(theme::SYSTEM, true));
    assert!(!theme::light_for(theme::SYSTEM, false));
}

#[gpui::test]
fn choosing_a_theme_repaints(cx: &mut TestAppContext) {
    let (_, cx) = open_settings(cx, FixtureWorkspace::sample(), SettingsTab::Appearance);
    assert!(!theme::is_light());
    click(cx, "Theme: Light");
    assert!(theme::is_light());
    assert_seen(cx, &["Theme: System, off"]);
    click(cx, "Theme: Dark");
    assert!(!theme::is_light());
}

fn over(color: gpui::Hsla, ground: gpui::Hsla) -> gpui::Hsla {
    let (top, below) = (color.to_rgb(), ground.to_rgb());
    let mix = |one: f32, other: f32| one * top.a + other * (1.0 - top.a);
    gpui::Rgba {
        r: mix(top.r, below.r),
        g: mix(top.g, below.g),
        b: mix(top.b, below.b),
        a: 1.0,
    }
    .into()
}

#[test]
fn labels_and_marks_meet_wcag_aa_on_every_ground() {
    for light in [false, true] {
        theme::set_light(light);
        for ground in [theme::void(), theme::raised(), theme::surface()] {
            assert!(
                contrast(theme::quiet(), ground) >= 4.5,
                "labels, light {light}"
            );
            assert!(
                contrast(theme::idle(), ground) >= if light { 4.5 } else { 3.0 },
                "dim rows, light {light}"
            );
            if light {
                for (name, mark) in [
                    ("empty bar segments", theme::track()),
                    ("off toggles", theme::edge()),
                    ("queued pods", theme::queued()),
                ] {
                    assert!(contrast(over(mark, ground), ground) >= 3.0, "{name}");
                }
            }
        }
    }
    theme::set_light(false);
}
