use std::f32::consts::{PI, TAU};

use gpui::{
    AnyElement, Context, Div, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels, Point,
    Role, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, canvas, div,
    prelude::FluentBuilder, px,
};
use orbist_protocol::fleet::{Action, DeviceControlView, DeviceView, View};
use qrcodegen::{QrCode, QrCodeEcc};

use super::super::common::{control, dot, icon, keycap, mono, size_of};
use super::super::draw::Brush;
use super::super::{
    ALLOW_DESKTOP_KEY, COPY_INVITE_KEY, NEW_INVITE_KEY, REFUSE_DESKTOP_KEY, REVOKE_INVITE_KEY,
    Shell,
};
use super::{
    Head, act, card, divided, floating, item, outline, quiet, row, section, segmented, titled,
};
use crate::flows::{Pairing, Profile};
use crate::keys::keycap_for;
use crate::pages::{Intent, PageState, TakeoverPrompt};
use crate::sources::{
    Device, DeviceAction, DeviceBoard, HeavyGate, Mate, PhoneInvite, TailscaleState,
};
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

fn move_progress(mv: &orbist_protocol::fleet::HomeMoveView, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Read-only rendering of stored move steps and receiver status");
    let aside = if mv.status == "cancelled" {
        outline(
            tr!("Move to {to}: Retry the move", to = mv.target),
            tr!("Retry the move"),
            Intent::RetryMove,
            cx,
        )
        .into_any_element()
    } else if mv.status == "active" {
        outline(
            tr!("Cancel move"),
            tr!("Cancel move"),
            Intent::CancelHomeMove(mv.id.clone()),
            cx,
        )
        .into_any_element()
    } else {
        div().into_any_element()
    };
    let glyph = match mv.status.as_str() {
        "completed" => "check",
        "cancelled" => "alert",
        _ => "refresh",
    };
    let header = format!("{} — {}", mv.text, mv.stage);
    let mut details = div().flex().flex_col().gap(px(4.0)).child(
        row(header.clone())
            .min_h(px(36.0))
            .child(icon(glyph, 15.0, theme::ember()))
            .child(
                div()
                    .flex_1()
                    .min_w(px(150.0))
                    .text_size(size_of(13.0))
                    .child(header),
            )
            .child(aside),
    );
    if !mv.steps.is_empty() {
        for (index, step) in mv.steps.iter().enumerate() {
            let marker = if step.done {
                "check"
            } else if index == usize::from(mv.step) && mv.status == "active" {
                "refresh"
            } else {
                "circle"
            };
            let color = if step.done {
                theme::accent()
            } else if index == usize::from(mv.step) && mv.status == "active" {
                theme::ember()
            } else {
                theme::quiet()
            };
            let label = format!("{}. {}", index + 1, step.name);
            details = details.child(
                row(label.clone())
                    .min_h(px(24.0))
                    .child(icon(marker, 12.0, color))
                    .child(div().text_size(size_of(12.5)).child(label)),
            );
        }
    }
    if let Some(phase) = &mv.receiver {
        let line = tr!("Receiver: {phase}", phase = phase);
        details = details.child(
            row(line.clone())
                .min_h(px(24.0))
                .child(mono(line, 12.0).text_color(theme::quiet())),
        );
    }
    card().child(details).into_any_element()
}

fn rollout_banner(device: &DeviceView) -> Option<AnyElement> {
    orbist_trace::skip!("Displays the coordinator's outstanding update order for this device");
    let (version, failed) = match device.control.as_ref()? {
        DeviceControlView::UpdateWaiting { version }
        | DeviceControlView::UpdateSent { version } => (version, false),
        DeviceControlView::UpdateFailed { version, .. } => (version, true),
        _ => return None,
    };
    let version = orbist_engine::execution::release_version(version)?;
    let text = if failed {
        tr!(
            "Version mismatch on {computer}. Update to {version} manually to resume work.",
            computer = device.name,
            version = version
        )
    } else {
        tr!(
            "Waiting for workers · {computer} needs to confirm {version}",
            computer = device.name,
            version = version
        )
    };
    Some(banner(
        "alert",
        text.clone(),
        text,
        div().into_any_element(),
    ))
}

fn banners(board: &DeviceBoard, cx: &mut Context<Shell>) -> Vec<AnyElement> {
    orbist_trace::skip!("Read-only rendering of move progress and standby status");
    let update = board.update.as_ref().map(|(computer, version)| {
        let go = act(
            tr!("Update {computer}", computer = computer),
            Intent::Device(computer.clone(), DeviceAction::Update),
            cx,
        )
        .h(px(24.0))
        .px(px(6.0))
        .child(mono(version.clone(), 12.0).text_color(theme::quiet()))
        .child(icon("chevron", 11.0, theme::quiet()))
        .into_any_element();
        let text = tr!("An update waits on {computer}", computer = computer);
        banner("download", format!("{text}: {version}"), text, go)
    });
    let moving = if let Some(mv) = &board.home_move {
        Some(move_progress(mv, cx))
    } else {
        board.moving.as_ref().map(|(to, progress)| {
            if *progress >= 100 {
                let spoken = tr!("Move to {to}: arrived", to = to);
                banner("check", spoken.clone(), spoken, div().into_any_element())
            } else {
                let spoken = tr!(
                    "Move to {to}: sending files, {progress}%, stalled",
                    to = to,
                    progress = progress
                );
                let retry = outline(
                    tr!("Move to {to}: Retry the move", to = to),
                    tr!("Retry the move"),
                    Intent::RetryMove,
                    cx,
                )
                .into_any_element();
                banner("alert", spoken.clone(), spoken, retry)
            }
        })
    };
    update.into_iter().chain(moving).collect()
}

fn mates(shell: &Shell, mates: &[Mate], cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("First mate controls reflect the available accounts");
    if mates.is_empty() {
        return card()
            .child(
                row(tr!("No first mates yet"))
                    .child(icon("brand", 22.0, theme::muted()))
                    .child(titled(
                        tr!("No first mates yet"),
                        tr!("Add a project and its first mate appears here with the computer it runs on."),
                    ))
                    .child(outline(
                        tr!("Add a project"),
                        tr!("Add a project"),
                        Intent::Open(crate::pages::SettingsTab::Projects),
                        cx,
                    )),
            )
            .into_any_element();
    }
    divided(mates.iter().map(|mate| {
        let intent = if mate.action == tr!("Take over") {
            if mate.here {
                Intent::PromptTakeover
            } else {
                Intent::PlannedTakeover(mate.computer.clone())
            }
        } else {
            shell.ask_setting(format!("{} {}", mate.action, mate.name))
        };
        let action = (!mate.action.is_empty()).then(|| {
            outline(
                format!("{}: {}", mate.name, mate.action),
                mate.action.clone(),
                intent,
                cx,
            )
        });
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
            .children(action)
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
    orbist_trace::skip!("Draws the device map from current state");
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
            .child(
                div()
                    .max_w_full()
                    .truncate()
                    .text_size(size_of(11.5))
                    .child(name.to_owned()),
            )
    };
    let mut marks = vec![node(tr!("this computer"), CENTER, false, theme::accent())];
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
    let spoken = tr!("Topology: {a0}", a0 = names.join(", "));
    div()
        .flex()
        .justify_center()
        .overflow_hidden()
        .child(
            control(SharedString::from(spoken.clone()), Role::Image, spoken)
                .relative()
                .flex_none()
                .w_full()
                .max_w(px(760.0))
                .overflow_hidden()
                .h(px(236.0))
                .child(wires)
                .children(marks)
                .children(updating),
        )
        .into_any_element()
}

fn unavailable_item(spoken: String, glyph: &str, entry: &str, reason: &str) -> AnyElement {
    orbist_trace::skip!("unavailable_item only renders a disabled menu entry with its reason");
    control(SharedString::from(spoken.clone()), Role::Button, spoken)
        .w_full()
        .px(px(12.0))
        .py(px(6.0))
        .flex()
        .flex_col()
        .items_start()
        .gap(px(2.0))
        .text_color(theme::quiet())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .text_size(size_of(13.0))
                .child(icon(glyph, 14.0, theme::quiet()))
                .child(entry.to_owned()),
        )
        .child(
            div()
                .pl(px(24.0))
                .text_size(size_of(11.0))
                .child(reason.to_owned()),
        )
        .into_any_element()
}

fn device_menu(device: &Device, fleet: &View, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!(
        "device_menu only builds view elements from current state and changes nothing"
    );
    let name = device.name.clone();
    let edit = |label: &str| Intent::Menu(format!("{label}: {name}"));
    let act_on = |action| Intent::Device(name.clone(), action);
    let phone = device.phone;
    let unavailable = device.control_unavailable.as_deref();
    let remove = if let Some(worker) = fleet.workers.iter().find(|w| !phone && w.id.0 == name) {
        (
            "trash",
            tr!("Review removal"),
            Intent::Fleet(Action::PreviewRetirement {
                worker: worker.id.clone(),
            }),
        )
    } else {
        ("trash", tr!("Remove"), act_on(DeviceAction::Remove))
    };
    floating(
        true,
        [
            ("download", tr!("Update app"), act_on(DeviceAction::Update)),
            (
                "refresh",
                tr!("Restart Orbist"),
                act_on(DeviceAction::Restart),
            ),
            ("pencil", tr!("Rename"), edit(tr!("Rename"))),
            ("globe", tr!("Change address"), edit(tr!("Change address"))),
            (
                "move",
                tr!("Move home here"),
                act_on(DeviceAction::MoveHome),
            ),
            (
                "shield",
                tr!("Appoint standby"),
                act_on(DeviceAction::AppointStandby),
            ),
            (
                "eye",
                tr!("Appoint witness"),
                act_on(DeviceAction::AppointWitness),
            ),
            (
                "shield",
                tr!("Allow device approval and revocation"),
                act_on(DeviceAction::PhoneAuthority(true)),
            ),
            (
                "shield",
                tr!("Disable device approval and revocation"),
                act_on(DeviceAction::PhoneAuthority(false)),
            ),
            remove,
        ]
        .into_iter()
        .filter(|(_, _, intent)| match intent {
            Intent::Device(_, DeviceAction::PhoneAuthority(_)) => phone,
            Intent::Device(_, DeviceAction::Remove) => true,
            Intent::Device(
                _,
                DeviceAction::MoveHome
                | DeviceAction::AppointStandby
                | DeviceAction::AppointWitness,
            ) => !phone && device.role != tr!("Home"),
            _ => !phone,
        })
        .map(|(glyph, entry, intent)| {
            let controlled = entry == tr!("Update app") || entry == tr!("Restart Orbist");
            let restart_only = entry == tr!("Restart Orbist")
                && fleet
                    .devices
                    .iter()
                    .any(|peer| peer.name == name && !peer.restart_supported);
            let reason = unavailable
                .filter(|_| controlled)
                .or_else(|| restart_only.then(|| tr!("Peer does not support remote restart")));
            if let Some(reason) = reason {
                return unavailable_item(
                    format!("{name}: {entry} — {reason}"),
                    glyph,
                    entry,
                    reason,
                );
            }
            item(format!("{name}: {entry}"), glyph, entry, intent, cx)
                .when(entry == tr!("Remove"), |line| {
                    line.text_color(theme::lava())
                })
                .into_any_element()
        }),
    )
}

#[allow(clippy::too_many_lines)]
fn device_row(
    index: usize,
    device: &Device,
    fleet: &View,
    state: &PageState,
    cx: &mut Context<Shell>,
) -> AnyElement {
    orbist_trace::skip!(
        "device_row only builds view elements from current state and changes nothing"
    );
    let menu = tr!("menu {a0}", a0 = device.name);
    let open = state.menu.as_deref() == Some(menu.as_str());
    let color = if device.progress.is_some() {
        theme::ember()
    } else {
        theme::muted()
    };
    let mut parts = Vec::new();
    if !device.address.is_empty() {
        parts.push(device.address.clone());
    }
    if let Some(route) = &device.route
        && !route.is_empty()
    {
        parts.push(route.clone());
    }
    if !device.status.is_empty() {
        parts.push(device.status.clone());
    }
    let contact = device.last_contact_ms.and_then(|ms| {
        i64::try_from(ms)
            .ok()
            .and_then(|s| jiff::Timestamp::from_millisecond(s).ok())
            .map(|ts| ts.strftime(tr!("%R UTC")).to_string())
    });
    let revision_summary = match (&device.desired_revision, &device.applied_revision) {
        (Some(desired), Some(applied)) if device.drift => Some(tr!(
            "Pending {applied} -> {desired}",
            applied = applied,
            desired = desired
        )),
        (_, Some(applied)) => Some(applied.clone()),
        _ => None,
    };
    let meta = [
        device.route.as_deref(),
        contact.as_deref(),
        revision_summary.as_deref(),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    let accounts = (!device.phone).then(|| {
        if device.accounts.is_empty() {
            tr!("no accounts").to_owned()
        } else {
            device.accounts.join(", ")
        }
    });
    parts.extend(accounts.clone());
    let opens = if device.phone {
        tr!("{name}: Phone details", name = device.name)
    } else {
        tr!("{name}: Health and history", name = device.name)
    };
    let detail = act(
        opens,
        Intent::Open(crate::pages::SettingsTab::DeviceHealth(index)),
        cx,
    )
    .flex_1()
    .min_w_0()
    .justify_start()
    .gap(px(12.0))
    .px(px(16.0))
    .py(px(10.0))
    .rounded(px(0.0))
    .child(icon(
        if device.phone { "phone" } else { "monitor" },
        15.0,
        theme::quiet(),
    ))
    .child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .items_start()
            .child(
                div()
                    .min_w_0()
                    .text_size(size_of(14.0))
                    .child(device.name.clone()),
            )
            .children((!device.role.is_empty()).then(|| {
                div()
                    .min_w_0()
                    .text_size(size_of(12.5))
                    .text_color(theme::quiet())
                    .child(device.role.clone())
            })),
    )
    .child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .items_start()
            .child(mono(device.address.clone(), 12.0).text_color(theme::quiet()))
            .children((!meta.is_empty()).then(|| mono(meta, 11.5).text_color(theme::quiet())))
            .children(accounts.map(|labels| mono(labels, 12.0).text_color(theme::quiet()))),
    )
    .child(
        div()
            .w(px(120.0))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(dot(color, 6.0))
            .child(mono(device.status.clone(), 12.0).text_color(color)),
    );
    let more = div()
        .relative()
        .flex_none()
        .pr(px(16.0))
        .child(
            act(tr!("{a0}: More", a0 = device.name), Intent::Menu(menu), cx)
                .size(px(28.0))
                .child(icon("dots", 16.0, theme::muted()))
                .on_click(|_, _, cx| cx.stop_propagation()),
        )
        .children(open.then(|| device_menu(device, fleet, cx)));
    control(
        SharedString::from(format!("device-{}", device.name)),
        Role::Group,
        format!("{}: {}", device.name, parts.join(", ")),
    )
    .flex()
    .items_center()
    .min_h(px(52.0))
    .child(detail)
    .child(more)
    .into_any_element()
}

fn yours(
    board: &DeviceBoard,
    fleet: &View,
    state: &PageState,
    cx: &mut Context<Shell>,
) -> AnyElement {
    orbist_trace::skip!("yours only builds view elements from current state and changes nothing");
    let mut rows = vec![topology(&board.devices)];
    rows.extend(
        board
            .devices
            .iter()
            .enumerate()
            .map(|(index, device)| device_row(index, device, fleet, state, cx)),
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

fn framed<E: Styled>(tile: E) -> E {
    tile.flex_1()
        .min_w(px(200.0))
        .justify_start()
        .gap(px(16.0))
        .p(px(16.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(theme::hairline())
        .bg(theme::surface())
        .text_size(size_of(14.0))
}

fn tile(spoken: &str, intent: Intent, cx: &mut Context<Shell>) -> Stateful<Div> {
    framed(act(spoken.to_owned(), intent, cx))
}

fn invite_addresses(link: &str) -> impl Iterator<Item = &str> {
    link.split(['?', '&'])
        .filter_map(|field| field.split_once('='))
        .filter(|(name, _)| matches!(*name, "at" | "also" | "addr"))
        .flat_map(|(_, value)| value.split(','))
        .filter(|address| address.parse::<std::net::SocketAddr>().is_ok())
}

fn invitation(invite: &PhoneInvite, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Renders the invitation; its actions dispatch traced intents");
    let action = |spoken: &str, text: &str, key: &str, intent: Intent, cx: &mut Context<Shell>| {
        outline(spoken.to_owned(), text.to_owned(), intent, cx)
            .gap(px(8.0))
            .child(keycap(keycap_for(key)))
    };
    let (expiry, copy) = match invite.minutes_left {
        Some(minutes) => (
            tr!("Expires in {minutes} min", minutes = minutes),
            Some(action(
                tr!("Add a phone: Copy link"),
                tr!("Copy link"),
                COPY_INVITE_KEY,
                Intent::CopyInvite(invite.link.clone()),
                cx,
            )),
        ),
        None => (tr!("This code has expired").to_owned(), None),
    };
    let actions = div()
        .flex()
        .flex_wrap()
        .items_start()
        .gap(px(8.0))
        .children(copy)
        .child(action(
            tr!("Add a phone: New code"),
            tr!("New code"),
            NEW_INVITE_KEY,
            Intent::InvitePhone,
            cx,
        ))
        .child(
            action(
                tr!("Add a phone: Revoke"),
                tr!("Revoke"),
                REVOKE_INVITE_KEY,
                Intent::RevokeInvites,
                cx,
            )
            .text_color(theme::lava()),
        );
    div()
        .flex()
        .items_start()
        .gap(px(16.0))
        .child(code(&invite.link))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(quiet(expiry))
                .children(
                    invite_addresses(&invite.link)
                        .map(|address| mono(address.to_owned(), 12.0).text_color(theme::quiet())),
                )
                .child(actions),
        )
        .into_any_element()
}

pub fn phone_dialog(shell: &Shell, cx: &mut Context<Shell>) -> Option<AnyElement> {
    orbist_trace::skip!("Renders the Add a phone dialog from the current invitation");
    if shell.pages.menu.as_deref() != Some(crate::pages::PHONE_DIALOG) {
        return None;
    }
    let invite = shell.sources().devices().invite;
    let body = match &invite {
        Some(invite) => invitation(invite, cx),
        None => div()
            .text_size(size_of(13.0))
            .text_color(theme::quiet())
            .child(tr!("Preparing the invitation…"))
            .into_any_element(),
    };
    let panel = control("add-phone-dialog", Role::Dialog, tr!("Add a phone: dialog"))
        .w(px(480.0))
        .max_w_full()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .p(px(20.0))
        .rounded(px(12.0))
        .border_1()
        .border_color(theme::hairline_strong())
        .bg(theme::raised())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_1()
                        .text_size(size_of(16.0))
                        .child(tr!("Add a phone")),
                )
                .child(outline(
                    tr!("Close"),
                    tr!("Close"),
                    Intent::Menu(crate::pages::PHONE_DIALOG.to_owned()),
                    cx,
                )),
        )
        .child(body);
    Some(
        super::super::search_panel::scrim()
            .items_center()
            .occlude()
            .child(panel)
            .into_any_element(),
    )
}

fn adders(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Renders the add tiles; their actions dispatch traced intents");
    let full = |resource, cx: &mut Context<Shell>| {
        let message = if resource == orbist_protocol::cloud::Resource::Phones {
            tr!("Phone limit reached")
        } else {
            tr!("Computer limit reached")
        };
        tile(
            message,
            Intent::Open(crate::pages::SettingsTab::PersonalCloud),
            cx,
        )
        .child(message)
        .child(tr!("View account limits"))
        .into_any_element()
    };
    let phone = if super::cloud::full(shell, orbist_protocol::cloud::Resource::Phones) {
        full(orbist_protocol::cloud::Resource::Phones, cx)
    } else {
        tile(tr!("Add a phone"), Intent::InvitePhone, cx)
            .child(code("orbist://join"))
            .child(tr!("Add a phone"))
            .into_any_element()
    };
    div()
        .flex()
        .flex_none()
        .flex_wrap()
        .gap(px(12.0))
        .child(
            if super::cloud::full(shell, orbist_protocol::cloud::Resource::Computers) {
                full(orbist_protocol::cloud::Resource::Computers, cx)
            } else {
                tile(tr!("Add a computer: Discover"), Intent::Discover, cx)
                    .child(icon("monitor", 24.0, theme::muted()))
                    .child(tr!("Add a computer"))
                    .into_any_element()
            },
        )
        .child(phone)
        .into_any_element()
}

fn pairing_countdown(expires_at_ms: u64) -> String {
    orbist_trace::skip!("Formats remaining pairing countdown from wall clock");
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    if now_ms >= expires_at_ms {
        return tr!("Expired").to_owned();
    }
    let remaining_secs = (expires_at_ms - now_ms) / 1000;
    let minutes = remaining_secs / 60;
    let seconds = remaining_secs % 60;
    tr!("In {m}m {s}s", m = minutes, s = seconds)
}

#[allow(clippy::too_many_lines)]
fn pairing(board: &DeviceBoard, cx: &mut Context<Shell>) -> Option<AnyElement> {
    orbist_trace::skip!("Renders device discovery and pairing section");
    let enrollment = board.enrollment?;
    let chosen = enrollment.chosen.map(|profile| profile.explain().0);
    let line = |spoken: String, title: String, text: String| row(spoken).child(titled(title, text));
    let mut rows: Vec<AnyElement> = Vec::new();
    for candidate in &board.discovered {
        let subtitle = format!(
            "{} · {} · {}",
            candidate.address,
            candidate.transport,
            tr!("Untrusted until authorized")
        );
        rows.push(
            line(
                format!("{}: {subtitle}", candidate.name),
                candidate.name.clone(),
                subtitle,
            )
            .into_any_element(),
        );
    }
    match enrollment.state {
        Pairing::Discovered => {
            rows.extend(Profile::ALL.into_iter().map(|profile| {
                let (name, text) = profile.explain();
                line(format!("{name}: {text}"), name.to_owned(), text.to_owned())
                    .child(outline(
                        tr!("{name}: Choose", name = name),
                        tr!("Choose"),
                        Intent::Choose(profile),
                        cx,
                    ))
                    .into_any_element()
            }));
        }
        Pairing::Waiting => {
            let mut waiting = line(
                tr!("Pairing: waiting for the other computer").to_owned(),
                tr!("Pairing").to_owned(),
                board.pairing.as_ref().map_or_else(
                    || tr!("Waiting for the other computer").to_owned(),
                    |pair| pair.progress.clone(),
                ),
            );
            if board.pairing.is_none() {
                waiting = waiting.child(outline(
                    tr!("Pairing: Authorize"),
                    tr!("Authorize"),
                    Intent::Authorize,
                    cx,
                ));
            }
            rows.push(
                waiting
                    .child(outline(
                        tr!("Pairing: Cancel"),
                        tr!("Cancel"),
                        Intent::CancelPairing,
                        cx,
                    ))
                    .into_any_element(),
            );
            if let Some(pair) = &board.pairing {
                let countdown = pairing_countdown(pair.expires_at_ms);
                rows.push(
                    line(
                        tr!("Code expires: {countdown}", countdown = countdown),
                        tr!("Code expires").to_owned(),
                        countdown,
                    )
                    .into_any_element(),
                );
                if !pair.compare_phrase.is_empty() {
                    rows.push(fact(tr!("Compare phrase"), &pair.compare_phrase));
                }
                if !pair.join_command.is_empty() {
                    rows.push(
                        line(
                            pair.join_command.clone(),
                            tr!("Join command").to_owned(),
                            pair.join_command.clone(),
                        )
                        .child(outline(
                            tr!("Copy command"),
                            tr!("Copy command"),
                            Intent::CopyInvite(pair.join_command.clone()),
                            cx,
                        ))
                        .into_any_element(),
                    );
                }
            } else {
                rows.push(
                    line(
                        tr!("Code expires: in 4m 30s").to_owned(),
                        tr!("Code expires").to_owned(),
                        tr!("In 4m 30s").to_owned(),
                    )
                    .into_any_element(),
                );
            }
        }
        Pairing::Paired => {
            let text = tr!("paired as {a0}", a0 = chosen.unwrap_or(tr!("Worker")));
            rows.push(
                line(
                    tr!("Pairing: {text}", text = text),
                    tr!("Pairing").to_owned(),
                    text,
                )
                .child(outline(
                    tr!("Pairing: Revoke"),
                    tr!("Revoke"),
                    Intent::Revoke,
                    cx,
                ))
                .into_any_element(),
            );
        }
        Pairing::Revoked => {
            rows.push(
                line(
                    tr!("Pairing: access revoked").to_owned(),
                    tr!("Pairing").to_owned(),
                    tr!("Access revoked").to_owned(),
                )
                .child(outline(
                    tr!("Pairing: Discover again"),
                    tr!("Discover again"),
                    Intent::Discover,
                    cx,
                ))
                .into_any_element(),
            );
        }
    }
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
                    tr!("{address}: End", address = address),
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

#[must_use]
pub fn tailscale_presentation(state: &TailscaleState) -> (&'static str, &str, bool) {
    orbist_trace::skip!("Pure presentation helper; the probe thread records state changes");
    match state {
        TailscaleState::Joined(address) => (tr!("Connected"), address.as_str(), true),
        TailscaleState::Unused(address) => (
            tr!("Tailscale is running, but Orbist has not joined"),
            address.as_str(),
            false,
        ),
        TailscaleState::SignedOut => (tr!("Tailscale is not signed in"), "", false),
        TailscaleState::Missing => (tr!("Tailscale is not running on this computer"), "", false),
        TailscaleState::Unreadable => (tr!("Cannot read Tailscale status"), "", false),
        TailscaleState::Pending => (tr!("Checking Tailscale…"), "", false),
    }
}

fn tailscale(state: &TailscaleState) -> AnyElement {
    orbist_trace::skip!("Render only; the probe thread records state changes");
    let (label, address, connected) = tailscale_presentation(state);
    card()
        .child(
            row(tr!(
                "Tailscale: {state} {shown}",
                state = label,
                shown = address
            ))
            .child(div().flex_1().text_size(size_of(14.0)).child(label))
            .child(mono(address.to_owned(), 12.0).text_color(theme::quiet()))
            .child(dot(
                if connected {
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

fn standby(board: &DeviceBoard, state: &PageState, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Read-only rendering of move progress and standby status");
    let standby = &board.standby;
    let mut rows = vec![
        fact(tr!("Active"), &standby.active),
        fact(tr!("Last checkpoint"), &standby.checkpoint),
    ];
    for (name, value) in [
        (tr!("Following successor"), &standby.successor),
        (tr!("Standby gap"), &standby.gap),
        (tr!("Witness"), &standby.witness),
        (tr!("Election"), &standby.election),
        (tr!("Remedy"), &standby.remedy),
    ] {
        rows.extend(value.as_ref().map(|value| fact(name, value)));
    }
    if state.takeover == TakeoverPrompt::Confirm {
        rows.push(
            row(tr!("Confirm takeover of the active home on this standby?"))
                .min_h(px(36.0))
                .child(
                    div()
                        .flex_1()
                        .text_size(size_of(13.0))
                        .child(tr!("Confirm takeover of the active home on this standby?")),
                )
                .child(outline(
                    tr!("Cancel"),
                    tr!("Cancel"),
                    Intent::CancelTakeover,
                    cx,
                ))
                .child(
                    outline(
                        tr!("Confirm take over"),
                        tr!("Confirm take over"),
                        Intent::ConfirmTakeover,
                        cx,
                    )
                    .text_color(theme::lava()),
                )
                .into_any_element(),
        );
    } else if standby.handoff.is_some() || standby.can_take_over {
        let button = if let Some(target) = &standby.handoff {
            if board
                .home_move
                .as_ref()
                .is_none_or(|moving| moving.status != "active")
            {
                let label = tr!("Move home to {target}", target = target);
                rows.push(
                    div()
                        .flex()
                        .items_center()
                        .min_h(px(36.0))
                        .child(div().flex_1())
                        .child(outline(
                            label.clone(),
                            label,
                            Intent::Device(target.clone(), DeviceAction::MoveHome),
                            cx,
                        ))
                        .into_any_element(),
                );
            }
            let spoken = tr!("Hand off to {target}", target = target);
            outline(
                spoken.clone(),
                spoken,
                Intent::PlannedTakeover(target.clone()),
                cx,
            )
        } else {
            outline(
                tr!("Take over"),
                tr!("Take over"),
                Intent::PromptTakeover,
                cx,
            )
        };
        rows.push(
            div()
                .flex()
                .items_center()
                .min_h(px(36.0))
                .child(div().flex_1())
                .child(button)
                .into_any_element(),
        );
    }
    divided(rows).into_any_element()
}

fn workload(board: &DeviceBoard, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Displays current placement constraints");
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
    let choose = row(tr!("Setting Workload"))
        .child(titled(
            tr!("Workload"),
            tr!("{a0} is recommended", a0 = placement.recommended.name()),
        ))
        .child(segmented(tr!("Workload"), options, picked, cx))
        .into_any_element();
    let mut rows = vec![
        choose,
        fact(
            tr!("Access profile"),
            board
                .enrollment
                .and_then(|e| e.chosen)
                .map_or(tr!("Worker, set separately"), |p| p.explain().0),
        ),
    ];
    if board.policies.is_empty() {
        rows.push(fact(tr!("Advanced"), tr!("CPU, memory and crew slots")));
    }
    rows.extend(
        board
            .refusals
            .iter()
            .map(|(route, reason)| fact(route, reason)),
    );
    divided(rows).into_any_element()
}

fn limits(
    (node, name, policy, recommended): &crate::sources::MachineRow,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> AnyElement {
    orbist_trace::skip!("Renders resource editors from the installed policy revision");
    let mut rows = Vec::new();
    if node.is_some() {
        let options = crate::flows::Workload::ALL
            .into_iter()
            .map(|p| {
                (
                    p.name().to_owned(),
                    Intent::Limit(node.clone(), "Preset", p.name().to_owned()),
                )
            })
            .collect();
        let active = format!("{:?}", policy.chosen.unwrap_or(*recommended));
        let picked = crate::flows::Workload::ALL
            .iter()
            .position(|p| p.name() == active)
            .unwrap_or_default();
        rows.push(
            row(name.clone())
                .child(titled(
                    name.clone(),
                    tr!("{a0} is recommended", a0 = format!("{recommended:?}")),
                ))
                .child(segmented(name, options, picked, cx))
                .into_any_element(),
        );
    }
    if let Some(chosen) = policy.chosen {
        rows.push(
            row(format!("{name} · {chosen:?}"))
                .child(titled(
                    tr!("Workload"),
                    tr!("Override · {value}", value = format!("{chosen:?}")),
                ))
                .child(outline(
                    format!("{name} · {}", tr!("Auto")),
                    tr!("Auto"),
                    Intent::Limit(node.clone(), "Preset", String::new()),
                    cx,
                ))
                .into_any_element(),
        );
    }
    for (label, value) in policy.limits() {
        let key = format!("{name} · {label}");
        let input = window.use_keyed_state(
            SharedString::from(format!("{key}:{}", policy.revision)),
            cx,
            |window, cx| gpui_component::input::InputState::new(window, cx).placeholder(label),
        );
        let detail = value.map_or_else(
            || tr!("Auto").to_owned(),
            |v| tr!("Override · {value}", value = v),
        );
        rows.push(
            row(key.clone())
                .child(titled(label, detail))
                .child(super::field(label, &input).w(px(145.)))
                .child(outline(
                    format!("{key} · {}", tr!("Save")),
                    tr!("Save"),
                    Intent::EditLimit(node.clone(), label, input),
                    cx,
                ))
                .child(outline(
                    format!("{key} · {}", tr!("Reset")),
                    tr!("Reset"),
                    Intent::Limit(node.clone(), label, String::new()),
                    cx,
                ))
                .into_any_element(),
        );
    }
    section(&format!("{name} · {}", tr!("Advanced")), divided(rows))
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

fn heavy(
    gate: &HeavyGate,
    input: &gpui::Entity<gpui_component::input::InputState>,
    cx: &mut Context<Shell>,
) -> AnyElement {
    orbist_trace::skip!("Render only; the service records heavy requests");
    let state = match &gate.busy {
        Some(reason) => tr!("Busy: {reason} ({load})", reason = reason, load = gate.load),
        None => tr!("Idle: {load}", load = gate.load),
    };
    let mut rows = vec![fact(tr!("Heavy gate"), &state)];
    if let Some((command, seconds)) = &gate.running {
        rows.push(fact(
            tr!("Running"),
            &tr!(
                "{command} · {seconds}s",
                command = command,
                seconds = seconds
            ),
        ));
    }
    if let Some(last) = &gate.last {
        rows.push(fact(tr!("Last heavy job"), last));
    }
    if let Some(notice) = &gate.notice {
        rows.push(fact(tr!("Heavy job"), notice));
    }
    rows.push(
        row(tr!("Run or stop a heavy job").to_owned())
            .child(super::field(tr!("Heavy command"), input).flex_1())
            .child(outline(
                tr!("Run heavy job"),
                tr!("Run heavy job"),
                Intent::RunHeavy(input.clone()),
                cx,
            ))
            .when(gate.running.is_some(), |line| {
                line.child(outline(
                    tr!("Stop heavy job"),
                    tr!("Stop heavy job"),
                    Intent::HeavyStop,
                    cx,
                ))
            })
            .into_any_element(),
    );
    divided(rows).into_any_element()
}

fn heavy_section(
    shell: &Shell,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> Option<AnyElement> {
    orbist_trace::skip!("Render only; the service records heavy requests");
    let gate = shell.sources().heavy_gate()?;
    let input = window.use_keyed_state(SharedString::from("heavy-command"), cx, |window, cx| {
        gpui_component::input::InputState::new(window, cx).placeholder(tr!("Heavy command"))
    });
    Some(section(
        &tr!("Heavy jobs on {computer}", computer = gate.computer),
        heavy(&gate, &input, cx),
    ))
}

#[allow(clippy::too_many_lines)]
pub fn view(
    shell: &Shell,
    state: &PageState,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> (Head, Vec<AnyElement>) {
    orbist_trace::skip!("Render only; device actions and probes record state changes");
    let board = shell.sources().devices();
    shell.desktop_request.set(board.requests.first().cloned());
    let mut body = Vec::new();
    if !board.requests.is_empty() {
        let rows = board.requests.iter().enumerate().map(|(index, request)| {
            let title = tr!(
                "Desktop requesting {role} access",
                role = format!("{:?}", request.role)
            );
            let action = |label: &str, key: &str, allow, cx: &mut Context<Shell>| {
                outline(
                    format!("{label} {}", request.fingerprint),
                    label.to_owned(),
                    Intent::DecideDesktop(request.clone(), allow),
                    cx,
                )
                .gap(px(8.0))
                .when(index == 0, |button| button.child(keycap(keycap_for(key))))
            };
            row(format!("{title} · {}", request.fingerprint))
                .child(
                    div()
                        .flex_1()
                        .child(title)
                        .child(mono(request.fingerprint.clone(), 12.0).text_color(theme::muted())),
                )
                .child(action(tr!("Allow"), ALLOW_DESKTOP_KEY, true, cx))
                .child(
                    action(tr!("Refuse"), REFUSE_DESKTOP_KEY, false, cx).text_color(theme::lava()),
                )
                .into_any_element()
        });
        body.push(section(tr!("Desktops asking to connect"), divided(rows)));
    }
    let fleet = shell.sources().fleet();
    body.extend(fleet.devices.iter().filter_map(rollout_banner));
    body.extend(banners(&board, cx));
    body.push(super::cloud::summary(shell, cx));
    body.push(section(
        tr!("Your first mates"),
        mates(shell, &board.mates, cx),
    ));
    body.push(section(
        tr!("Your devices"),
        yours(&board, &fleet, state, cx),
    ));
    for device in board.devices.iter().filter(|device| !device.phone) {
        for label in [tr!("Rename"), tr!("Change address")] {
            let key = format!("{label}: {}", device.name);
            if state.menu.as_deref() != Some(&key) {
                continue;
            }
            let input =
                window.use_keyed_state(SharedString::from(key.clone()), cx, |window, cx| {
                    gpui_component::input::InputState::new(window, cx).placeholder(label)
                });
            let save = if label == tr!("Rename") {
                Intent::RenameDevice(device.name.clone(), input.clone())
            } else {
                Intent::AddressDevice(device.name.clone(), input.clone())
            };
            body.push(
                row(key.clone())
                    .child(super::field(label, &input).flex_1())
                    .child(outline(tr!("Cancel"), tr!("Cancel"), Intent::Menu(key), cx))
                    .child(outline(format!("{label} {}", device.name), label, save, cx))
                    .into_any_element(),
            );
        }
    }
    body.extend(super::fleet::devices(&fleet, cx));
    body.push(adders(shell, cx));
    body.extend(pairing(&board, cx));
    if !board.connections.is_empty() {
        body.push(section(
            tr!("Connections from other devices"),
            connections(&board, cx),
        ));
    }
    body.push(section(
        tr!("Tailscale on this computer"),
        tailscale(&board.tailscale),
    ));
    body.push(section(tr!("Standby"), standby(&board, state, cx)));
    body.push(section(
        tr!("How much work this computer takes"),
        workload(&board, cx),
    ));
    body.extend(heavy_section(shell, window, cx));
    for machine in &board.policies {
        body.push(limits(machine, window, cx));
    }
    body.push(section(tr!("Settings in effect"), in_effect(&board)));
    for config in &board.configurations {
        let mut rows = vec![
            row(format!("standalone-homes-{}", config.node.0))
                .child(titled(
                    tr!("Manage standalone harness homes"),
                    tr!("Opt in to manage isolated logins and standalone harness homes"),
                ))
                .child(outline(
                    format!("standalone-homes-toggle-{}", config.node.0),
                    if config.standalone_homes {
                        tr!("Enabled")
                    } else {
                        tr!("Off")
                    },
                    Intent::SetStandaloneHomes(config.node.0.clone(), !config.standalone_homes),
                    cx,
                ))
                .into_any_element(),
        ];
        for item in &config.settings {
            let mut detail = format!(
                "{} · {} · {} / {}",
                item.source, item.target, item.applied_revision, item.desired_revision
            );
            if let Some(limit) = &item.policy_limit {
                detail.push_str(" · ");
                detail.push_str(limit);
            }
            if item.pending {
                detail.push_str(" · ");
                detail.push_str(tr!("Pending"));
            }
            let mut line = row(format!("{}: {}: {}", config.node.0, item.key, item.value))
                .child(titled(format!("{} · {}", item.key, item.value), detail));
            if item.conflict.is_some() {
                line = line
                    .child(outline(
                        format!("keep-desired-{}-{}", config.node.0, item.key),
                        tr!("Keep desired"),
                        Intent::ResolveSettingConflict {
                            node: config.node.0.clone(),
                            key: item.key.clone(),
                            keep_ours: true,
                        },
                        cx,
                    ))
                    .child(outline(
                        format!("keep-local-{}-{}", config.node.0, item.key),
                        tr!("Keep local"),
                        Intent::ResolveSettingConflict {
                            node: config.node.0.clone(),
                            key: item.key.clone(),
                            keep_ours: false,
                        },
                        cx,
                    ));
            }
            rows.push(line.into_any_element());
        }
        body.push(section(
            &tr!(
                "{machine} configuration · {applied} / {desired}",
                machine = config.machine,
                applied = config.applied_revision,
                desired = config.desired_revision
            ),
            divided(rows),
        ));
    }
    (
        Head::new(
            tr!("Devices"),
            tr!("Where your first mates live and which devices reach them."),
        ),
        body,
    )
}

#[cfg(test)]
mod tests {
    use super::tailscale_presentation;
    use crate::sources::TailscaleState;

    #[test]
    fn invitation_lists_only_phone_addresses() {
        let link = "orbist://join?as=view&at=100.64.0.1:47624&key=pin&code=secret&also=[::1]:1234,192.168.1.2:47624";
        assert_eq!(
            super::invite_addresses(link).collect::<Vec<_>>(),
            ["100.64.0.1:47624", "[::1]:1234", "192.168.1.2:47624"]
        );
    }

    #[test]
    fn tailscale_labels_cover_every_system_state() {
        crate::locale::choose("English");
        assert_eq!(
            tailscale_presentation(&TailscaleState::Joined("100.64.0.3".to_owned())),
            ("Connected", "100.64.0.3", true)
        );
        assert_eq!(
            tailscale_presentation(&TailscaleState::Unused("100.64.0.3".to_owned())),
            (
                "Tailscale is running, but Orbist has not joined",
                "100.64.0.3",
                false
            )
        );
        assert_eq!(
            tailscale_presentation(&TailscaleState::SignedOut),
            ("Tailscale is not signed in", "", false)
        );
        assert_eq!(
            tailscale_presentation(&TailscaleState::Missing),
            ("Tailscale is not running on this computer", "", false)
        );
        assert_eq!(
            tailscale_presentation(&TailscaleState::Unreadable),
            ("Cannot read Tailscale status", "", false)
        );
        assert_eq!(
            tailscale_presentation(&TailscaleState::Pending),
            ("Checking Tailscale…", "", false)
        );
    }
}
