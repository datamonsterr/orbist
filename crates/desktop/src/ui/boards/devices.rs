use std::f32::consts::{PI, TAU};

use gpui::{
    AnyElement, Context, Hsla, IntoElement, ParentElement, Pixels, Point, Role, SharedString,
    Styled, Window, canvas, div, prelude::FluentBuilder, px,
};
use qrcodegen::{QrCode, QrCodeEcc};

use super::super::Shell;
use super::super::common::{control, dot, icon, mono, size_of};
use super::super::draw::Brush;
use super::{Head, act, card, divided, item, outline, popup, row, section, segmented, titled};
use crate::flows::{Constraint, Enrollment, Pairing, Profile};
use crate::pages::{Intent, PageState};
use crate::sources::{Device, DeviceAction, DeviceBoard, Mate};
use crate::theme;

const SPOTS: [(f32, f32); 4] = [(170.0, 60.0), (170.0, 180.0), (590.0, 60.0), (590.0, 180.0)];
const CENTER: (f32, f32) = (380.0, 110.0);

fn banner(glyph: &str, spoken: String, text: String, aside: AnyElement) -> AnyElement {
    card()
        .child(
            row(spoken)
                .min_h(px(40.0))
                .child(icon(glyph, 15.0, theme::ember()))
                .child(
                    div()
                        .flex_1()
                        .min_w(px(150.0))
                        .text_size(size_of(13.0))
                        .child(text),
                )
                .child(aside),
        )
        .into_any_element()
}

fn banners(board: &DeviceBoard, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    let update = board.update.as_ref().map(|(computer, version)| {
        let go = act(
            format!("Update {computer}"),
            Intent::Device(computer.clone(), DeviceAction::Update),
            cx,
        )
        .h(px(24.0))
        .px(px(6.0))
        .child(mono(version.clone(), 12.0).text_color(theme::quiet()))
        .child(icon("chevron", 11.0, theme::quiet()))
        .into_any_element();
        let text = format!("An update waits on {computer}");
        banner("download", format!("{text}: {version}"), text, go)
    });
    let moving = board.moving.as_ref().map(|(to, progress)| {
        if *progress >= 100 {
            let spoken = format!("Move to {to}: arrived");
            banner("check", spoken.clone(), spoken, div().into_any_element())
        } else {
            let spoken = format!("Move to {to}: sending files, {progress}%, stalled");
            let retry = outline(
                format!("Move to {to}: Retry the move"),
                "Retry the move",
                Intent::RetryMove,
                cx,
            )
            .into_any_element();
            banner("alert", spoken.clone(), spoken, retry)
        }
    });
    update.into_iter().chain(moving).collect()
}

fn mates(mates: &[Mate], cx: &mut Context<Shell>) -> AnyElement {
    divided(mates.iter().map(|mate| {
        row(format!("{}: {}", mate.name, mate.computer))
            .child(icon(
                "brand",
                22.0,
                if mate.here {
                    theme::accent()
                } else {
                    theme::muted()
                },
            ))
            .child(
                titled(mate.name.clone(), "")
                    .child(mono(mate.computer.clone(), 12.0).text_color(theme::quiet())),
            )
            .child(outline(
                format!("{}: {}", mate.name, mate.action),
                mate.action.clone(),
                Intent::Ask(format!("{} {}", mate.action, mate.name)),
                cx,
            ))
            .into_any_element()
    }))
    .into_any_element()
}

fn stand(origin: Point<Pixels>, (x, y): (f32, f32), color: Hsla, window: &mut Window) {
    let brush = Brush::solid(origin, 1.0, color);
    brush.polyline(&[(x, y + 13.0), (x, y + 19.0)], false, window);
    brush.polyline(&[(x - 11.0, y + 19.0), (x + 11.0, y + 19.0)], false, window);
}

fn draw_wires(
    origin: Point<Pixels>,
    lines: &[(Device, (f32, f32))],
    phones: &[bool],
    colors: (Hsla, Hsla, Hsla, Hsla, Hsla),
    window: &mut Window,
) {
    let (wire, accent, fill, ember, muted) = colors;
    for (device, spot) in lines {
        let mut brush = Brush::solid(origin, 1.0, wire);
        if device.restricted {
            brush.dashes = &[5.0, 5.0];
        }
        brush.polyline(&[CENTER, *spot], false, window);
        if let Some(progress) = device.progress {
            Brush::solid(origin, 2.0, wire).circle(*spot, 34.0, window);
            let end = -PI / 2.0 + TAU * f32::from(progress.min(100)) / 100.0;
            Brush::solid(origin, 2.5, ember).arc(*spot, (34.0, 34.0), -PI / 2.0, end, window);
        }
    }
    Brush::solid(origin, 1.0, fill).disc(CENTER, 34.0, window);
    Brush::solid(origin, 1.5, accent).circle(CENTER, 34.0, window);
    let spots =
        std::iter::once((CENTER, accent)).chain(lines.iter().map(|(_, spot)| (*spot, muted)));
    for ((spot, color), phone) in spots.zip(phones) {
        if !phone {
            stand(origin, spot, color, window);
        }
    }
    for (device, (x, y)) in lines {
        if device.progress.is_none() {
            let color = if device.restricted { wire } else { muted };
            let right = if device.phone { 17.0 } else { 27.0 };
            Brush::solid(origin, 1.0, color).disc((x + right, y - 14.0), 4.0, window);
        }
    }
}

fn topology(devices: &[Device]) -> AnyElement {
    let others: Vec<(Device, (f32, f32))> = devices
        .iter()
        .skip(1)
        .zip(SPOTS)
        .map(|(device, spot)| (device.clone(), spot))
        .collect();
    let lines = others.clone();
    let colors = (
        theme::hairline_strong(),
        theme::accent(),
        theme::accent_fill(),
        theme::ember(),
        theme::muted(),
    );
    let phones: Vec<bool> = devices.iter().map(|device| device.phone).collect();
    let wires = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            draw_wires(bounds.origin, &lines, &phones, colors, window);
        },
    )
    .absolute()
    .size_full();
    let node = |name: &str, spot: (f32, f32), phone: bool, color: gpui::Hsla| {
        let (width, height) = if phone { (18.0, 30.0) } else { (34.0, 26.0) };
        div()
            .absolute()
            .left(px(spot.0 - 50.0))
            .top(px(spot.1 - height / 2.0))
            .w(px(100.0))
            .flex()
            .flex_col()
            .items_center()
            .gap(px(22.0))
            .child(
                div()
                    .w(px(width))
                    .h(px(height))
                    .rounded(px(4.0))
                    .border_1()
                    .border_color(color)
                    .bg(theme::raised()),
            )
            .child(div().text_size(size_of(11.5)).child(name.to_owned()))
    };
    let mut marks = vec![node("this computer", CENTER, false, theme::accent())];
    for (device, spot) in &others {
        marks.push(node(&device.name, *spot, device.phone, theme::muted()));
    }
    let updating: Vec<_> = others
        .iter()
        .filter(|(device, _)| device.progress.is_some())
        .map(|(device, spot)| {
            div()
                .absolute()
                .left(px(spot.0 + 44.0))
                .top(px(spot.1 - 16.0))
                .text_size(size_of(11.0))
                .text_color(theme::ember())
                .child(device.status.clone())
        })
        .collect();
    let names: Vec<&str> = devices.iter().map(|device| device.name.as_str()).collect();
    let spoken = format!("Topology: {}", names.join(", "));
    div()
        .flex()
        .justify_center()
        .overflow_hidden()
        .child(
            control(SharedString::from(spoken.clone()), Role::Image, spoken)
                .relative()
                .flex_none()
                .w(px(760.0))
                .h(px(236.0))
                .child(wires)
                .children(marks)
                .children(updating),
        )
        .into_any_element()
}

fn device_menu(device: &Device, cx: &mut Context<Shell>) -> AnyElement {
    let name = device.name.clone();
    let ask = |text: &str| Intent::Ask(format!("{text} {name}"));
    let act_on = |action| Intent::Device(name.clone(), action);
    popup(
        [
            ("download", "Update app", act_on(DeviceAction::Update)),
            ("refresh", "Restart Orbist", act_on(DeviceAction::Restart)),
            ("pencil", "Rename", ask("Rename the computer")),
            ("globe", "Change address", ask("Change the address of")),
            ("trash", "Remove", act_on(DeviceAction::Remove)),
        ]
        .map(|(glyph, entry, intent)| {
            item(format!("{name}: {entry}"), glyph, entry, intent, cx)
                .when(entry == "Remove", |line| line.text_color(theme::lava()))
                .into_any_element()
        }),
    )
}

fn device_row(device: &Device, state: &PageState, cx: &mut Context<Shell>) -> AnyElement {
    let menu = format!("menu {}", device.name);
    let open = state.menu.as_deref() == Some(menu.as_str());
    let color = if device.progress.is_some() {
        theme::ember()
    } else {
        theme::muted()
    };
    let accounts = if device.accounts.is_empty() {
        "no accounts".to_owned()
    } else {
        device.accounts.join(", ")
    };
    row(format!(
        "{}: {}, {}, {accounts}",
        device.name, device.address, device.status
    ))
    .child(icon(
        if device.phone { "phone" } else { "monitor" },
        15.0,
        theme::quiet(),
    ))
    .child(
        div()
            .flex_1()
            .min_w(px(120.0))
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(div().text_size(size_of(14.0)).child(device.name.clone()))
            .child(
                div()
                    .text_size(size_of(12.5))
                    .text_color(theme::quiet())
                    .child(device.role.clone()),
            ),
    )
    .child(mono(device.address.clone(), 12.0).text_color(theme::quiet()))
    .child(
        div()
            .w(px(130.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(dot(color, 6.0))
            .child(mono(device.status.clone(), 12.0).text_color(color)),
    )
    .child(
        div()
            .relative()
            .child(
                act(format!("{}: More", device.name), Intent::Menu(menu), cx)
                    .size(px(28.0))
                    .child(icon("dots", 16.0, theme::muted())),
            )
            .children(open.then(|| device_menu(device, cx))),
    )
    .into_any_element()
}

fn yours(board: &DeviceBoard, state: &PageState, cx: &mut Context<Shell>) -> AnyElement {
    let mut rows = vec![topology(&board.devices)];
    rows.extend(
        board
            .devices
            .iter()
            .map(|device| device_row(device, state, cx)),
    );
    divided(rows).into_any_element()
}

fn code(link: &str) -> AnyElement {
    let grid = QrCode::encode_text(link, QrCodeEcc::Medium).ok();
    let size = grid.as_ref().map_or(0, QrCode::size);
    let lines = (0..size).map(|y| {
        div().flex().children((0..size).map(|x| {
            let dark = grid.as_ref().is_some_and(|code| code.get_module(x, y));
            div()
                .size(px(3.0))
                .when(dark, |module| module.bg(gpui::black()))
        }))
    });
    div()
        .flex_none()
        .p(px(6.0))
        .rounded(px(6.0))
        .bg(gpui::white())
        .children(lines)
        .into_any_element()
}

fn adders(link: &str, cx: &mut Context<Shell>) -> AnyElement {
    let tile = |spoken: &str, intent: Intent, cx: &mut Context<Shell>| {
        act(spoken.to_owned(), intent, cx)
            .flex_1()
            .min_w(px(200.0))
            .justify_start()
            .gap(px(16.0))
            .p(px(16.0))
            .rounded(px(12.0))
            .border_1()
            .border_color(theme::hairline())
            .bg(theme::surface())
            .text_size(size_of(14.0))
    };
    div()
        .flex()
        .flex_wrap()
        .gap(px(12.0))
        .child(
            tile("Add a computer: Discover", Intent::Discover, cx)
                .child(icon("monitor", 24.0, theme::muted()))
                .child("Add a computer"),
        )
        .child(
            tile("Add a phone", Intent::Ask("Pair my phone".to_owned()), cx)
                .child(code(link))
                .child("Add a phone"),
        )
        .into_any_element()
}

fn pairing(current: Option<Enrollment>, cx: &mut Context<Shell>) -> Option<AnyElement> {
    let enrollment = current?;
    let chosen = enrollment.chosen.map(|profile| profile.explain().0);
    let line = |spoken: String, title: String, text: String| row(spoken).child(titled(title, text));
    let rows: Vec<AnyElement> = match enrollment.state {
        Pairing::Discovered => Profile::ALL
            .into_iter()
            .map(|profile| {
                let (name, text) = profile.explain();
                line(format!("{name}: {text}"), name.to_owned(), text.to_owned())
                    .child(outline(
                        format!("{name}: Choose"),
                        "Choose",
                        Intent::Choose(profile),
                        cx,
                    ))
                    .into_any_element()
            })
            .collect(),
        Pairing::Waiting => vec![
            line(
                "Pairing: waiting for the other computer".to_owned(),
                "Pairing".to_owned(),
                "Waiting for the other computer".to_owned(),
            )
            .child(outline(
                "Pairing: Authorize",
                "Authorize",
                Intent::Authorize,
                cx,
            ))
            .child(outline(
                "Pairing: Cancel",
                "Cancel",
                Intent::CancelPairing,
                cx,
            ))
            .into_any_element(),
            line(
                "Code expires: in 4m 30s".to_owned(),
                "Code expires".to_owned(),
                "In 4m 30s".to_owned(),
            )
            .into_any_element(),
        ],
        Pairing::Paired => {
            let text = format!("paired as {}", chosen.unwrap_or("Worker"));
            vec![
                line(format!("Pairing: {text}"), "Pairing".to_owned(), text)
                    .child(outline("Pairing: Revoke", "Revoke", Intent::Revoke, cx))
                    .into_any_element(),
            ]
        }
        Pairing::Revoked => vec![
            line(
                "Pairing: access revoked".to_owned(),
                "Pairing".to_owned(),
                "Access revoked".to_owned(),
            )
            .child(outline(
                "Pairing: Discover again",
                "Discover again",
                Intent::Discover,
                cx,
            ))
            .into_any_element(),
        ],
    };
    Some(divided(rows).into_any_element())
}

fn connections(board: &DeviceBoard, cx: &mut Context<Shell>) -> AnyElement {
    divided(board.connections.iter().map(|(address, added)| {
        row(format!("{address}: {added}"))
            .child(mono(address.clone(), 13.0).flex_1())
            .child(
                div()
                    .text_size(size_of(12.5))
                    .text_color(theme::quiet())
                    .child(added.clone()),
            )
            .child(
                act(
                    format!("{address}: End"),
                    Intent::EndConnection(address.clone()),
                    cx,
                )
                .size(px(28.0))
                .child(icon("x", 12.0, theme::quiet())),
            )
            .into_any_element()
    }))
    .into_any_element()
}

fn tailscale(address: Option<&String>) -> AnyElement {
    let state = if address.is_some() {
        "Connected"
    } else {
        "Not connected"
    };
    let shown = address.cloned().unwrap_or_default();
    card()
        .child(
            row(format!("Tailscale: {state} {shown}"))
                .child(div().flex_1().text_size(size_of(14.0)).child(state))
                .child(mono(shown.clone(), 12.0).text_color(theme::quiet()))
                .child(dot(
                    if address.is_some() {
                        theme::accent()
                    } else {
                        theme::idle()
                    },
                    7.0,
                )),
        )
        .into_any_element()
}

fn fact(name: &str, value: &str) -> AnyElement {
    let spoken = format!("{name}: {value}");
    row(spoken)
        .min_h(px(34.0))
        .py(px(5.0))
        .text_size(size_of(13.0))
        .child(
            div()
                .w(px(150.0))
                .text_color(theme::quiet())
                .child(name.to_owned()),
        )
        .child(div().flex_1().min_w(px(150.0)).child(value.to_owned()))
        .into_any_element()
}

fn standby(board: &DeviceBoard) -> AnyElement {
    let standby = &board.standby;
    let mut rows = vec![
        fact("Active", &standby.active),
        fact("Last checkpoint", &standby.checkpoint),
    ];
    for (name, value) in [
        ("Standby gap", &standby.gap),
        ("Witness", &standby.witness),
        ("Election", &standby.election),
        ("Remedy", &standby.remedy),
    ] {
        rows.extend(value.as_ref().map(|value| fact(name, value)));
    }
    divided(rows).into_any_element()
}

fn workload(board: &DeviceBoard, cx: &mut Context<Shell>) -> AnyElement {
    let placement = &board.placement;
    let order = placement.order();
    let picked = order
        .iter()
        .position(|workload| *workload == placement.active())
        .unwrap_or(0);
    let options = order
        .iter()
        .map(|workload| (workload.name().to_owned(), Intent::Preset(*workload)))
        .collect();
    let choose = row("Setting Workload")
        .child(titled(
            "Workload",
            format!("{} is recommended", placement.recommended.name()),
        ))
        .child(segmented("Workload", options, picked, cx))
        .into_any_element();
    let mut rows = vec![
        choose,
        fact("Access profile", "Worker, set separately"),
        fact("Advanced", "CPU, memory and crew slots"),
    ];
    rows.extend(
        board
            .refusals
            .iter()
            .copied()
            .map(Constraint::refusal)
            .map(|(route, reason)| fact(route, reason)),
    );
    divided(rows).into_any_element()
}

fn in_effect(board: &DeviceBoard) -> AnyElement {
    divided(
        board
            .configuration
            .rows()
            .into_iter()
            .map(|entry| fact(&entry.label, &entry.value)),
    )
    .into_any_element()
}

pub fn view(shell: &Shell, state: &PageState, cx: &mut Context<Shell>) -> (Head, Vec<AnyElement>) {
    let board = shell.sources().devices();
    let mut body = banners(&board, cx);
    body.push(section("Your first mates", mates(&board.mates, cx)));
    body.push(section("Your devices", yours(&board, state, cx)));
    body.push(adders(&board.phone_link, cx));
    body.extend(pairing(board.enrollment, cx));
    body.push(section(
        "Connections from other devices",
        connections(&board, cx),
    ));
    body.push(section(
        "Tailscale on this computer",
        tailscale(board.tailscale.as_ref()),
    ));
    body.push(section("Standby", standby(&board)));
    body.push(section(
        "How much work this computer takes",
        workload(&board, cx),
    ));
    body.push(section("Settings in effect", in_effect(&board)));
    (
        Head::new(
            "Devices",
            "Where your first mates live and which devices reach them.",
        ),
        body,
    )
}
