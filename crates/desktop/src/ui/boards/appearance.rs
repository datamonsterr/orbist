use gpui::{
    AnyElement, BoxShadow, Context, Div, IntoElement, ParentElement, StatefulInteractiveElement,
    Styled, div, hsla, point, px,
};

use super::super::Shell;
use super::super::common::{button, icon, size_of};
use super::super::settings_figures::steps;
use super::{Head, act, divided, label, link, outline, row, section, segmented, switch, titled};
use crate::pages::{Flag, Intent};
use crate::sources::{
    APP_FONTS, Appearance, CARD_SIZES, CODE_FONTS, READING_FONTS, SIZES, STYLES, THEMES,
};
use crate::theme;

fn value(name: &str, value: &str) -> AnyElement {
    label(format!("{name}: {value}"))
        .text_size(size_of(13.0))
        .text_color(theme::muted())
        .child(value.to_owned())
        .into_any_element()
}

fn line(name: &str, hint: &str, controls: Vec<AnyElement>) -> AnyElement {
    row(format!("Setting {name}"))
        .child(titled(name.to_owned(), hint.to_owned()))
        .children(controls)
        .into_any_element()
}

fn flag(name: &str, hint: &str, on: bool, which: Flag, cx: &mut Context<Shell>) -> AnyElement {
    line(
        name,
        hint,
        vec![switch(name, on, Intent::Toggle(which), cx)],
    )
}

fn level(name: &str, amount: u8, step: fn(i8) -> Intent, cx: &mut Context<Shell>) -> AnyElement {
    let less = outline(format!("{name}: Less"), "–", step(-10), cx).into_any_element();
    let more = outline(format!("{name}: More"), "+", step(10), cx).into_any_element();
    line(
        name,
        "",
        vec![
            value(name, &format!("{amount}%")),
            less,
            steps(amount).into_any_element(),
            more,
        ],
    )
}

fn mini_window(back: u32, mark: u32) -> AnyElement {
    let bar = |width: f32| {
        div()
            .w(px(width))
            .h(px(5.0))
            .rounded_full()
            .bg(hsla(0.62, 0.15, 0.55, 0.6))
    };
    div()
        .w_full()
        .h(px(78.0))
        .flex()
        .gap(px(8.0))
        .p(px(8.0))
        .rounded(px(8.0))
        .bg(gpui::rgb(back))
        .child(
            div()
                .w(px(22.0))
                .h_full()
                .rounded(px(4.0))
                .bg(hsla(0.62, 0.15, 0.55, 0.25)),
        )
        .child(
            div()
                .flex_1()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .justify_center()
                .child(bar(110.0))
                .child(bar(72.0))
                .child(
                    div()
                        .w(px(44.0))
                        .h(px(8.0))
                        .rounded_full()
                        .bg(gpui::rgb(mark)),
                ),
        )
        .into_any_element()
}

fn themes(picked: usize, cx: &mut Context<Shell>) -> AnyElement {
    let swatches = [
        (0x05_07_0d, 0x7f_dc_ff),
        (0xf2_f5_fb, 0x2b_8f_c0),
        (0x1a_1b_26, 0x7a_a2_f7),
        (0x28_2a_36, 0xbd_93_f9),
        (0x1e_1e_2e, 0x89_b4_fa),
        (0x6b_73_85, 0x7f_dc_ff),
    ];
    let mut tiles: Vec<AnyElement> = THEMES
        .iter()
        .zip(swatches)
        .enumerate()
        .map(|(index, (name, (back, mark)))| {
            let current = index == picked;
            let tile = button(("theme", index), format!("Theme: {name}"))
                .flex_col()
                .items_start()
                .gap(px(8.0))
                .w(px(248.0))
                .p(px(8.0))
                .rounded(px(12.0))
                .border_1()
                .border_color(if current {
                    theme::accent()
                } else {
                    theme::hairline()
                })
                .child(mini_window(back, mark))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .justify_between()
                        .items_center()
                        .text_size(size_of(13.0))
                        .child(*name)
                        .children(current.then(|| icon("check", 14.0, theme::accent()))),
                )
                .on_click(cx.listener(move |shell, _, window, cx| {
                    shell.run_setting(&Intent::Theme(index), window, cx);
                }));
            if current {
                tile.shadow(vec![BoxShadow {
                    color: theme::accent().opacity(0.35),
                    offset: point(px(0.0), px(0.0)),
                    blur_radius: px(16.0),
                    spread_radius: px(0.0),
                    inset: false,
                }])
                .into_any_element()
            } else {
                tile.into_any_element()
            }
        })
        .collect();
    tiles.push(
        act(
            "Theme: Make my own",
            Intent::Ask("Make me a theme".to_owned()),
            cx,
        )
        .flex_col()
        .w(px(248.0))
        .h(px(122.0))
        .rounded(px(12.0))
        .border_1()
        .border_dashed()
        .border_color(theme::hairline_strong())
        .text_size(size_of(13.0))
        .text_color(theme::quiet())
        .child(icon("plus", 18.0, theme::quiet()))
        .child("Make my own")
        .into_any_element(),
    );
    div()
        .flex()
        .flex_wrap()
        .gap(px(8.0))
        .children(tiles)
        .into_any_element()
}

fn font(name: &str, chosen: &str, slot: usize, cx: &mut Context<Shell>) -> AnyElement {
    let change = link(
        format!("{name}: Change"),
        "Change",
        Intent::NextFont(slot),
        cx,
    );
    line(
        name,
        "",
        vec![value(name, chosen), change.into_any_element()],
    )
}

fn pick(names: &[&'static str], index: usize) -> &'static str {
    names.get(index).copied().unwrap_or("")
}

fn language(now: &Appearance, cx: &mut Context<Shell>) -> Div {
    let change = link("Language: Change", "Change", Intent::NextLanguage, cx).into_any_element();
    divided([line(
        "Language",
        "What Orbist writes its labels in",
        vec![value("Language", &now.language), change],
    )])
}

fn looks(now: &Appearance, cx: &mut Context<Shell>) -> Div {
    let sizes = SIZES
        .iter()
        .map(|size| (format!("{size}%"), Intent::Size(*size)))
        .collect();
    let size = segmented(
        "Size",
        sizes,
        SIZES
            .iter()
            .position(|size| *size == now.scale)
            .unwrap_or(0),
        cx,
    );
    let cards = CARD_SIZES
        .iter()
        .enumerate()
        .map(|(index, name)| ((*name).to_owned(), Intent::CardSize(index)))
        .collect();
    let card_size = segmented("Default card size", cards, now.card_size, cx);
    divided([
        line("Size", "", vec![size]),
        row(format!(
            "Default card size, {} chosen",
            pick(&CARD_SIZES, now.card_size)
        ))
        .child(titled("Default card size", "How large a card opens"))
        .child(card_size)
        .into_any_element(),
        flag(
            "Keep cards maximized",
            "",
            now.keep_maximized,
            Flag::KeepMaximized,
            cx,
        ),
        flag(
            "Show views side by side on wide windows",
            "",
            now.side_by_side,
            Flag::SideBySide,
            cx,
        ),
        flag(
            "Crew model names",
            "",
            now.crew_model_names,
            Flag::CrewModelNames,
            cx,
        ),
        flag(
            "Group crew animation by project",
            "",
            now.group_crew,
            Flag::GroupCrew,
            cx,
        ),
        level("Window wash", now.wash, Intent::Wash, cx),
        flag(
            "Reduce motion",
            "",
            now.reduced_motion,
            Flag::ReducedMotion,
            cx,
        ),
    ])
}

fn fonts(now: &Appearance, cx: &mut Context<Shell>) -> Div {
    divided([
        font("App font", pick(&APP_FONTS, now.app_font), 0, cx),
        font(
            "Reading font",
            pick(&READING_FONTS, now.reading_font),
            1,
            cx,
        ),
        font("Code font", pick(&CODE_FONTS, now.code_font), 2, cx),
    ])
}

fn music(now: &Appearance, cx: &mut Context<Shell>) -> Div {
    let style = pick(&STYLES, now.style);
    let next_style = link("Style: Change", "Change", Intent::NextStyle, cx).into_any_element();
    let show = link(
        "Yours: Show",
        "Show",
        Intent::Ask("Show my music styles".to_owned()),
        cx,
    )
    .into_any_element();
    let describe = outline(
        "Your own music: Describe your own",
        "Describe your own",
        Intent::Ask("Make ambient music that sounds like ".to_owned()),
        cx,
    )
    .into_any_element();
    divided([
        line("Style", "", vec![value("Style", style), next_style]),
        line("Yours", "", vec![value("Yours", "2 styles"), show]),
        line("Your own music", "", vec![describe]),
        level("Volume", now.volume, Intent::Volume, cx),
        flag(
            "Pause when you're away",
            "",
            now.pause_when_away,
            Flag::PauseWhenAway,
            cx,
        ),
    ])
}

pub fn view(shell: &Shell, cx: &mut Context<Shell>) -> (Head, Vec<AnyElement>) {
    let now = shell.sources().appearance();
    let voice = shell.sources().voice();
    let language = language(&now, cx);
    let looks = looks(&now, cx);
    let fonts = fonts(&now, cx);
    let music = music(&now, cx);
    let sounds = divided([
        line(
            "Voice model",
            "",
            vec![value("Voice model", &voice.notice())],
        ),
        flag("Mute", "", voice.muted, Flag::Mute, cx),
        flag("Music", "", voice.music, Flag::Music, cx),
        flag("Notice sound", "", now.notice_sound, Flag::NoticeSound, cx),
    ]);

    (
        Head::new("Appearance", "Size, color, fonts and sound."),
        vec![
            section("Language", language),
            section("Appearance", looks),
            section("Theme", themes(now.theme, cx)),
            section("Fonts", fonts),
            section("Ambient music", music),
            section("Voice and notices", sounds),
        ],
    )
}
