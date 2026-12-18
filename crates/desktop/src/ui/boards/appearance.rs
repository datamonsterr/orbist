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
        .font_family(theme::mono())
        .text_size(size_of(12.5))
        .text_color(theme::muted())
        .child(value.to_owned())
        .into_any_element()
}

fn leading(glyph: &str) -> AnyElement {
    orbist_trace::skip!("Builds a row icon element");
    crate::ui::common::glyph(glyph, 16.0, theme::quiet())
}

fn line(glyph: &str, name: &str, hint: &str, controls: Vec<AnyElement>) -> AnyElement {
    row(tr!("Setting {name}", name = name))
        .child(leading(glyph))
        .child(titled(name.to_owned(), hint.to_owned()))
        .children(controls)
        .into_any_element()
}

fn flag(glyph: &str, name: &str, on: bool, which: Flag, cx: &mut Context<Shell>) -> AnyElement {
    line(
        glyph,
        name,
        "",
        vec![switch(name, on, Intent::Toggle(which), cx)],
    )
}

fn level(
    glyph: &str,
    name: &str,
    amount: u8,
    step: fn(i8) -> Intent,
    cx: &mut Context<Shell>,
) -> AnyElement {
    let less = outline(tr!("{name}: Less", name = name), "–", step(-10), cx).into_any_element();
    let more = outline(tr!("{name}: More", name = name), "+", step(10), cx).into_any_element();
    line(
        glyph,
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
    ];
    let mut tiles: Vec<AnyElement> = THEMES
        .iter()
        .take(theme::SYSTEM)
        .zip(swatches)
        .enumerate()
        .map(|(index, (name, (back, mark)))| {
            let current = index == picked;
            let tile = button(("theme", index), tr!("Theme: {name}", name = name))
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
            tr!("Theme: Make my own"),
            Intent::Ask(tr!("Make me a theme").to_owned()),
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
        .child(tr!("Make my own"))
        .into_any_element(),
    );
    let follow = picked == theme::SYSTEM;
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(div().flex().flex_wrap().gap(px(8.0)).children(tiles))
        .child(divided([line(
            "monitor",
            tr!("Follow the system theme"),
            "",
            vec![switch(
                &tr!("Theme: {name}", name = tr!("System")),
                follow,
                Intent::Theme(if follow { 0 } else { theme::SYSTEM }),
                cx,
            )],
        )]))
        .into_any_element()
}

fn font(glyph: &str, name: &str, chosen: &str, slot: usize, cx: &mut Context<Shell>) -> AnyElement {
    let change = link(
        tr!("{name}: Change", name = name),
        tr!("Change"),
        Intent::NextFont(slot),
        cx,
    );
    line(
        glyph,
        name,
        "",
        vec![value(name, chosen), change.into_any_element()],
    )
}

fn pick(names: &[&'static str], index: usize) -> &'static str {
    names.get(index).copied().unwrap_or("")
}

fn language(now: &Appearance, cx: &mut Context<Shell>) -> Div {
    let change = link(
        tr!("Language: Change"),
        tr!("Change"),
        Intent::NextLanguage,
        cx,
    )
    .into_any_element();
    divided([line(
        "globe",
        tr!("Language"),
        "",
        vec![value(tr!("Language"), &now.language), change],
    )])
}

fn looks(now: &Appearance, cx: &mut Context<Shell>) -> Div {
    orbist_trace::skip!("Builds appearance controls from saved preferences");
    let mut choices = SIZES.to_vec();
    let selected = choices.binary_search(&now.scale).unwrap_or_else(|at| {
        choices.insert(at, now.scale);
        at
    });
    let sizes = choices
        .iter()
        .map(|size| (format!("{size}%"), Intent::Size(*size)))
        .collect();
    let size = segmented(tr!("Size"), sizes, selected, cx);
    let cards = CARD_SIZES
        .iter()
        .enumerate()
        .map(|(index, name)| ((*name).to_owned(), Intent::CardSize(index)))
        .collect();
    let card_size = segmented(tr!("Default card size"), cards, now.card_size, cx);
    divided([
        line("type", tr!("Size"), "", vec![size]),
        row(tr!(
            "Default card size, {a0} chosen",
            a0 = pick(&CARD_SIZES, now.card_size)
        ))
        .child(leading("cards"))
        .child(titled(tr!("Default card size"), ""))
        .child(card_size)
        .into_any_element(),
        flag(
            "max",
            tr!("Keep cards maximized"),
            now.keep_maximized,
            Flag::KeepMaximized,
            cx,
        ),
        flag(
            "cols",
            tr!("Show views side by side on wide windows"),
            now.side_by_side,
            Flag::SideBySide,
            cx,
        ),
        flag(
            "cpu",
            tr!("Crew model names"),
            now.crew_model_names,
            Flag::CrewModelNames,
            cx,
        ),
        flag(
            "folder",
            tr!("Group crew animation by project"),
            now.group_crew,
            Flag::GroupCrew,
            cx,
        ),
        level("drop", tr!("Window wash"), now.wash, Intent::Wash, cx),
        flag(
            "pulse",
            tr!("Reduce motion"),
            now.reduced_motion,
            Flag::ReducedMotion,
            cx,
        ),
    ])
}

fn fonts(now: &Appearance, cx: &mut Context<Shell>) -> Div {
    divided([
        font(
            "type",
            tr!("App font"),
            pick(&APP_FONTS, now.app_font),
            0,
            cx,
        ),
        font(
            "book",
            tr!("Reading font"),
            pick(&READING_FONTS, now.reading_font),
            1,
            cx,
        ),
        font(
            "code",
            tr!("Code font"),
            pick(&CODE_FONTS, now.code_font),
            2,
            cx,
        ),
    ])
}

fn music(now: &Appearance, cx: &mut Context<Shell>) -> Div {
    let style = pick(&STYLES, now.style);
    let next_style =
        link(tr!("Style: Change"), tr!("Change"), Intent::NextStyle, cx).into_any_element();
    let show = link(
        tr!("Yours: Show"),
        tr!("Show"),
        Intent::Ask(tr!("Show my music styles").to_owned()),
        cx,
    )
    .into_any_element();
    let describe = outline(
        tr!("Your own music: Describe your own"),
        tr!("Describe your own"),
        Intent::Ask(tr!("Make ambient music that sounds like ").to_owned()),
        cx,
    )
    .into_any_element();
    divided([
        line(
            "music",
            tr!("Style"),
            "",
            vec![value(tr!("Style"), style), next_style],
        ),
        line(
            "spark",
            tr!("Yours"),
            "",
            vec![value(tr!("Yours"), tr!("2 styles")), show],
        ),
        line("doc", tr!("Your own music"), "", vec![describe]),
        level("vol", tr!("Volume"), now.volume, Intent::Volume, cx),
        flag(
            "pause",
            tr!("Pause when you're away"),
            now.pause_when_away,
            Flag::PauseWhenAway,
            cx,
        ),
    ])
}

pub fn view(shell: &Shell, cx: &mut Context<Shell>) -> (Head, Vec<AnyElement>) {
    let now = shell.sources().appearance();
    orbist_trace::skip!("Display the local download status and retry control");
    let voice = shell.model_status();
    let mut model = vec![value(tr!("Voice model"), &voice.notice())];
    let action = match &voice.download {
        crate::flows::Download::Missing => Some(tr!("Download")),
        crate::flows::Download::Failed { .. } => Some(tr!("Retry")),
        _ => None,
    };
    if let Some(action) = action {
        model.push(
            button(
                "download-model",
                tr!("{action} voice model", action = action),
            )
            .child(action)
            .on_click(cx.listener(|shell, _, _, cx| shell.download_model(cx)))
            .into_any_element(),
        );
    }
    let language = language(&now, cx);
    let looks = looks(&now, cx);
    let fonts = fonts(&now, cx);
    let music = music(&now, cx);
    let sounds = divided([
        line("mic", tr!("Voice model"), "", model),
        flag("vol", tr!("Mute"), voice.muted, Flag::Mute, cx),
        flag("music", tr!("Music"), voice.music, Flag::Music, cx),
        flag(
            "bell",
            tr!("Notice sound"),
            now.notice_sound,
            Flag::NoticeSound,
            cx,
        ),
    ]);

    (
        Head::new(tr!("Appearance"), tr!("Size, color, fonts and sound.")),
        vec![
            section(tr!("Language"), language),
            section(tr!("Appearance"), looks),
            section(tr!("Theme"), themes(now.theme, cx)),
            section(tr!("Fonts"), fonts),
            section(tr!("Ambient music"), music),
            section(tr!("Voice and notices"), sounds),
        ],
    )
}
