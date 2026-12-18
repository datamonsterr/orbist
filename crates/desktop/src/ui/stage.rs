use std::collections::HashMap;
use std::f32::consts::{PI, TAU};
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, BoxShadow, Context, Hsla, IntoElement, ParentElement,
    Role, StatefulInteractiveElement, Styled, WeakEntity, canvas, div, point, px, svg,
};
use gpui_component::input::Input;

use super::common::{button, control, icon, keycap, mono, size_of};
use super::draw::{Brush, tesseract};
use super::{CLOCK_FPS, Change, Motion, Shell};
use crate::keys::{Command, labelled};
use crate::layout::{Placement, RING, STAGE_HEIGHT, STAGE_WIDTH, orbit};
use crate::model::{CrewState, Crewmate, Provider};
use crate::motion;
use crate::session::{Focus, Overlay};
use crate::theme;

const CLOCK_SECONDS: u16 = 3600;
const GLOW_BANDS: u8 = 20;
const GLOW_RADIUS: f32 = 110.0;

#[derive(Clone)]
struct Scene {
    appearance: Option<[u8; 2]>,
    crew: Vec<Crewmate>,
    selected: Option<String>,
    shell: WeakEntity<Shell>,
    changes: HashMap<String, Change>,
}

pub fn state_color(state: CrewState) -> Hsla {
    orbist_trace::skip!("Pure theme color lookup for crew state");
    match state {
        CrewState::Queued | CrewState::Blocked => theme::queued(),
        CrewState::Working => theme::ember(),
        CrewState::Asking | CrewState::Landed => theme::accent(),
        CrewState::Failed => theme::lava(),
    }
}

pub(super) fn glow(color: Hsla, radius: f32) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color,
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(radius),
        spread_radius: px(0.0),
        inset: false,
    }]
}

fn broken(brush: Brush, middle: (f32, f32), radius: f32, diameter: f32, window: &mut gpui::Window) {
    let color = brush.color;
    Brush {
        color: color.opacity(0.7),
        dashes: &[9.0, 7.0],
        ..brush
    }
    .circle(middle, radius, window);
    let crack = [(0.80, 0.08), (0.5, 0.42), (0.62, 0.54), (0.20, 0.92)]
        .map(|(x, y)| (x * diameter, y * diameter));
    Brush {
        width: 2.2,
        ..brush
    }
    .polyline(&crack, false, window);
}

fn ticked(brush: Brush, middle: (f32, f32), radius: f32, diameter: f32, window: &mut gpui::Window) {
    let color = brush.color;
    Brush {
        color: color.opacity(0.14),
        ..brush
    }
    .disc(middle, radius, window);
    Brush {
        color: color.opacity(0.5),
        ..brush
    }
    .circle(middle, radius, window);
    let badge = (diameter * 41.0 / 48.0, diameter * 41.0 / 48.0);
    Brush {
        color: theme::void(),
        ..brush
    }
    .disc(badge, diameter / 6.0, window);
    Brush {
        width: 1.2,
        ..brush
    }
    .circle(badge, diameter / 6.0, window);
    let tick = [(-3.5, 0.0), (-1.0, 2.5), (3.5, -2.5)]
        .map(|(x, y)| (badge.0 + x * diameter / 48.0, badge.1 + y * diameter / 48.0));
    Brush {
        width: 1.4,
        ..brush
    }
    .polyline(&tick, false, window);
}

fn ring(state: CrewState, diameter: f32, elapsed: f32) -> AnyElement {
    orbist_trace::skip!("Pure canvas ring drawing for crew state");
    let color = state_color(state);
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let brush = Brush::solid(bounds.origin, 1.0, color);
            let middle = (diameter / 2.0, diameter / 2.0);
            let radius = diameter * 22.0 / 48.0;
            match state {
                CrewState::Queued => Brush {
                    width: 1.8,
                    dashes: &[2.0, 5.0],
                    ..brush
                }
                .circle(middle, radius, window),
                CrewState::Blocked => {
                    Brush {
                        width: 1.6,
                        dashes: &[4.0, 4.0],
                        ..brush
                    }
                    .circle(middle, radius, window);
                    Brush {
                        color: color.opacity(0.45),
                        width: 1.0,
                        ..brush
                    }
                    .circle(middle, radius * 0.82, window);
                }
                CrewState::Working => {
                    Brush {
                        color: color.opacity(0.18),
                        ..brush
                    }
                    .circle(middle, radius, window);
                    let start = motion::comet_angle(elapsed);
                    let tip = start + PI * 0.43;
                    Brush::solid(bounds.origin, 1.0, color).disc(
                        (middle.0 + radius * tip.cos(), middle.1 + radius * tip.sin()),
                        1.8,
                        window,
                    );
                    Brush {
                        width: 1.6,
                        ..brush
                    }
                    .arc(
                        middle,
                        (radius, radius),
                        start,
                        start + PI * 0.43,
                        window,
                    );
                }
                CrewState::Asking => {
                    let breath = motion::beacon(elapsed);
                    Brush {
                        color: color.opacity(0.1),
                        ..brush
                    }
                    .disc(middle, radius + 1.0, window);
                    Brush {
                        width: 1.5,
                        color: color.opacity(0.25 + 0.6 * breath),
                        ..brush
                    }
                    .circle(
                        middle,
                        radius * (1.0 + 0.06 * breath) + 4.0,
                        window,
                    );
                    Brush::solid(bounds.origin, 1.0, color).disc(
                        (middle.0, middle.1 - radius - 4.0),
                        2.5,
                        window,
                    );
                }
                CrewState::Failed => broken(brush, middle, radius, diameter, window),
                CrewState::Landed => ticked(brush, middle, radius, diameter, window),
            }
        },
    )
    .size_full()
    .into_any_element()
}

pub fn crew_pod(provider: Provider, state: CrewState, diameter: f32) -> AnyElement {
    let color = state_color(state);
    div()
        .relative()
        .flex_none()
        .size(px(diameter))
        .child(
            div()
                .absolute()
                .size_full()
                .child(ring(state, diameter, 0.2)),
        )
        .child(
            div()
                .absolute()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(mark(
                    provider,
                    state == CrewState::Failed,
                    diameter * 0.56,
                    color,
                )),
        )
        .into_any_element()
}

fn mark(provider: Provider, broken: bool, size: f32, color: Hsla) -> AnyElement {
    let path = if broken {
        provider.mark_path().replace(".svg", "-broken.svg")
    } else {
        provider.mark_path().to_owned()
    };
    svg()
        .path(path)
        .size(px(size))
        .text_color(color)
        .into_any_element()
}

fn needs_you_badge(key: &str, diameter: f32) -> AnyElement {
    orbist_trace::skip!("Pure canvas badge for a waiting crewmate");
    control(
        gpui::SharedString::from(format!("needs-you-{key}")),
        Role::Label,
        tr!("Needs you").to_owned(),
    )
    .absolute()
    .top(px(diameter + 4.0))
    .left(px(-14.0))
    .px(px(6.0))
    .py(px(1.5))
    .rounded(px(999.0))
    .bg(theme::raised())
    .border_1()
    .border_color(theme::accent())
    .text_size(size_of(10.0))
    .text_color(theme::accent())
    .child(tr!("Needs you"))
    .into_any_element()
}

fn pod(scene: &Scene, crew: &Crewmate, placed: &Placement, elapsed: f32) -> AnyElement {
    orbist_trace::skip!("Pure canvas pod rendering");
    let diameter = placed.diameter;
    let color = state_color(placed.state);
    let glyph = match placed.state {
        CrewState::Working => 0.6 * motion::thrum(elapsed),
        _ => 0.6,
    } * diameter;
    let glyph_color = match placed.state {
        CrewState::Failed => color.opacity(motion::flicker(elapsed)),
        _ => color,
    };
    let halo = match placed.state {
        CrewState::Working => Some(glow(theme::ember_glow().opacity(0.14), 12.0)),
        CrewState::Asking => Some(glow(theme::accent_glow().opacity(0.14), 16.0)),
        CrewState::Queued | CrewState::Blocked | CrewState::Failed | CrewState::Landed => None,
    };
    let selected = scene.selected.as_deref() == Some(crew.key.as_str());
    let top = placed.y - diameter / 2.0
        + if placed.state == CrewState::Asking {
            motion::step_forward(elapsed)
        } else {
            0.0
        };
    let change = scene.changes.get(&crew.key).copied();
    let shell = scene.shell.clone();
    let key = crew.key.clone();
    control(
        gpui::SharedString::from(format!("pod-{}", crew.key)),
        Role::Button,
        crew.accessible_label(),
    )
    .absolute()
    .left(px(placed.x - diameter / 2.0))
    .top(px(top))
    .size(px(diameter))
    .rounded_full()
    .opacity(if placed.state == CrewState::Queued {
        placed.opacity.max(0.9)
    } else {
        placed.opacity
    })
    .cursor_pointer()
    .on_click(move |_, window, cx| {
        let _ignored_when_closed = shell.update(cx, |shell, cx| {
            shell.session.focus_crew(&key);
            shell.sync_focus(window, cx);
        });
    })
    .child(
        div()
            .absolute()
            .size_full()
            .rounded_full()
            .children(halo.map(|shadow| {
                div()
                    .absolute()
                    .left(px(diameter * 0.2))
                    .top(px(diameter * 0.2))
                    .size(px(diameter * 0.6))
                    .rounded_full()
                    .shadow(shadow)
            }))
            .child(ring(placed.state, diameter, elapsed)),
    )
    .child(
        div()
            .absolute()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(mark(
                crew.provider,
                placed.state == CrewState::Failed,
                glyph,
                glyph_color,
            )),
    )
    .children(selected.then(|| {
        div()
            .absolute()
            .left(px(-5.0))
            .top(px(-5.0))
            .size(px(diameter + 10.0))
            .rounded_full()
            .border_1()
            .border_color(theme::accent_glow())
    }))
    .children((placed.state == CrewState::Asking).then(|| needs_you_badge(&crew.key, diameter)))
    .into_any_element_with(change, placed, top)
}

trait Transition {
    fn into_any_element_with(
        self,
        change: Option<Change>,
        placed: &Placement,
        top: f32,
    ) -> AnyElement;
}

impl Transition for gpui::Stateful<gpui::Div> {
    fn into_any_element_with(
        self,
        change: Option<Change>,
        placed: &Placement,
        top: f32,
    ) -> AnyElement {
        let diameter = placed.diameter;
        let left = placed.x - diameter / 2.0;
        match change {
            Some(Change::Grew { from, revision }) => {
                let center = (placed.x, top + diameter / 2.0);
                self.with_animation(
                    gpui::SharedString::from(format!("grow-{}-{revision}", placed.key)),
                    Animation::new(Duration::from_millis(motion::GROW_MILLIS)),
                    move |element, progress| {
                        let size = motion::between(from, diameter, progress);
                        element
                            .size(px(size))
                            .left(px(center.0 - size / 2.0))
                            .top(px(center.1 - size / 2.0))
                    },
                )
                .into_any_element()
            }
            Some(Change::Landed { from, revision }) => self
                .with_animation(
                    gpui::SharedString::from(format!("fold-{}-{revision}", placed.key)),
                    Animation::new(Duration::from_millis(motion::FOLD_MILLIS)),
                    move |element, progress| {
                        element
                            .left(px(motion::between(from.0, left, progress)))
                            .top(px(motion::between(from.1, top, progress)))
                    },
                )
                .into_any_element(),
            None => self.into_any_element(),
        }
    }
}

fn layer(paint: impl FnOnce(gpui::Point<gpui::Pixels>, &mut gpui::Window) + 'static) -> AnyElement {
    canvas(
        |_, _, _| (),
        move |bounds, (), window, _| paint(bounds.origin, window),
    )
    .absolute()
    .size_full()
    .into_any_element()
}

fn scenery(scene: &Scene, elapsed: f32) -> Vec<AnyElement> {
    let placements = orbit(&scene.crew, elapsed);
    let asking = placements
        .iter()
        .find(|placed| placed.state == CrewState::Asking)
        .map(|placed| (placed.x, placed.y + placed.diameter / 2.0 + 2.0));
    let back = layer(|origin, window| {
        let center = (RING.center_x, RING.center_y);
        let radius = (RING.radius_x, RING.radius_y);
        Brush::solid(origin, 1.0, theme::hairline()).arc(center, radius, PI, TAU, window);
        Brush {
            dashes: &[2.0, 4.0],
            ..Brush::solid(origin, 1.0, theme::hairline_strong())
        }
        .curve(
            (60.0, 440.0),
            (93.0, 420.0),
            (127.0, 420.0),
            (160.0, 440.0),
            window,
        );
    });
    orbist_trace::skip!("Paint the selected mate on each animation frame");
    let mark = scene.appearance.map(super::common::project_mark);
    let tint = mark.map_or_else(theme::accent, |(_, color)| color);
    let halo = layer(move |origin, window| {
        for band in 1..=GLOW_BANDS {
            Brush::solid(origin, 1.0, tint.opacity(0.14 / f32::from(GLOW_BANDS))).disc(
                (RING.center_x, RING.center_y),
                GLOW_RADIUS * f32::from(band) / f32::from(GLOW_BANDS),
                window,
            );
        }
    });
    let mate = control("first-mate", Role::Image, tr!("First mate"))
        .absolute()
        .left(px(290.0))
        .top(px(160.0))
        .size(px(180.0))
        .flex()
        .items_center()
        .justify_center()
        .child(match mark {
            Some((glyph, color)) => icon(glyph, 92.0, color),
            None => layer(move |origin, window| {
                tesseract(origin, 180.0, elapsed, window);
            }),
        })
        .into_any_element();
    let front = layer(move |origin, window| {
        let center = (RING.center_x, RING.center_y);
        let radius = (RING.radius_x, RING.radius_y);
        Brush::solid(origin, 1.0, theme::ring_front()).arc(center, radius, 0.0, PI, window);
        if let Some((x, y)) = asking {
            Brush {
                dashes: &[3.0, 5.0],
                ..Brush::solid(origin, 1.2, tint.opacity(0.8))
            }
            .curve((x, y), (x, 515.0), (128.0, 500.0), (128.0, 562.0), window);
        }
    });
    let pods = |behind: bool| {
        placements
            .iter()
            .filter(move |placed| placed.behind == behind)
            .filter_map(|placed| {
                let crew = scene.crew.iter().find(|crew| crew.key == placed.key)?;
                Some(pod(scene, crew, placed, elapsed))
            })
            .collect::<Vec<_>>()
    };
    let mut layers = vec![back];
    layers.extend(pods(true));
    layers.push(halo);
    layers.push(mate);
    layers.push(front);
    layers.extend(pods(false));
    layers
}

fn orbit_view(shell: &Shell, scene: Scene, cx: &mut Context<Shell>) -> AnyElement {
    let base = div().absolute().size_full();
    let paused = shell.clock_paused();
    match shell.motion {
        Motion::Frozen(elapsed) => base.children(scenery(&scene, elapsed)).into_any_element(),
        Motion::Live if paused || cx.reduce_motion() => {
            base.children(scenery(&scene, 0.0)).into_any_element()
        }
        Motion::Live => base
            .with_animation(
                "orbit-clock",
                Animation::new(Duration::from_secs(u64::from(CLOCK_SECONDS)))
                    .repeat_synced()
                    .with_max_fps(CLOCK_FPS),
                move |element, delta| {
                    element.children(scenery(&scene, delta * f32::from(CLOCK_SECONDS)))
                },
            )
            .into_any_element(),
    }
}

fn composer(
    shell: &Shell,
    asking: Option<Provider>,
    waiting: usize,
    cx: &mut Context<Shell>,
) -> AnyElement {
    orbist_trace::skip!("The Talk action records device status separately");
    let waiting_pill = (waiting > 0).then(|| {
        let label = if waiting == 1 {
            tr!("1 decision waiting").to_owned()
        } else {
            tr!("{a0} decisions waiting", a0 = waiting).to_owned()
        };
        button("composer-waiting", label.clone())
            .flex_none()
            .h(px(26.0))
            .px(px(9.0))
            .rounded(px(999.0))
            .border_1()
            .border_color(theme::accent())
            .bg(theme::raised())
            .text_size(size_of(11.0))
            .text_color(theme::accent())
            .child(label)
            .on_click(cx.listener(|shell, _, window, cx| {
                shell.open_overlay(Overlay::Cards, window, cx);
            }))
    });
    let replying = asking.map(|provider| {
        control(
            "replying",
            Role::Image,
            tr!("Replying to {a0}", a0 = provider.name()),
        )
        .flex_none()
        .size(px(26.0))
        .rounded_full()
        .border_1()
        .border_color(theme::accent())
        .flex()
        .items_center()
        .justify_center()
        .shadow(glow(theme::accent_glow().opacity(0.12), 10.0))
        .child(mark(provider, false, 14.0, theme::accent()))
    });
    div()
        .absolute()
        .left(px(100.0))
        .top(px(560.0))
        .w(px(560.0))
        .h(px(48.0))
        .rounded_full()
        .border_1()
        .border_color(theme::hairline_strong())
        .bg(theme::composer())
        .flex()
        .items_center()
        .gap(px(10.0))
        .pl(px(12.0))
        .pr(px(8.0))
        .children(replying)
        .children(waiting_pill)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(size_of(13.5))
                .child(Input::new(&shell.composer).appearance(false)),
        )
        .child(shell.talk_control(cx))
        .child(shell.dictation.control(cx))
        .into_any_element()
}

fn summary(crew: &Crewmate, cx: &mut Context<Shell>) -> AnyElement {
    let color = state_color(crew.state);
    let steps = (0..crew.steps_total).map(|step| {
        let fill = if step < crew.steps_done {
            theme::accent()
        } else if step == crew.steps_done && crew.state != CrewState::Landed {
            color
        } else {
            theme::track()
        };
        div().flex_1().h(px(4.0)).rounded(px(2.0)).bg(fill)
    });
    let fact = |name: &str, value: &str| {
        div()
            .flex()
            .items_center()
            .gap(px(5.0))
            .child(icon(name, 13.0, theme::quiet()))
            .child(mono(value.to_owned(), 12.0))
    };
    let action = crew.state.primary_action();
    div()
        .absolute()
        .top(px(28.0))
        .right(px(24.0))
        .w(px(288.0))
        .bg(theme::raised())
        .border_1()
        .border_color(theme::hairline_strong())
        .rounded(px(16.0))
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .flex_none()
                        .size(px(32.0))
                        .rounded_full()
                        .border_1()
                        .border_color(color)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(mark(crew.provider, false, 17.0, color)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .child(
                            div()
                                .text_size(size_of(14.0))
                                .truncate()
                                .child(crew.title.clone()),
                        )
                        .child(
                            mono(format!("{} · {}", crew.key, crew.provider.name()), 11.0)
                                .text_color(theme::quiet()),
                        ),
                )
                .child(
                    button("close-summary", Command::Dismiss.accessible_label())
                        .size(px(24.0))
                        .child(icon("close", 12.0, theme::muted()))
                        .on_click(cx.listener(|shell, _, window, cx| shell.dismiss(window, cx))),
                ),
        )
        .child(div().flex().gap(px(3.0)).children(steps))
        .child(
            div()
                .flex()
                .justify_between()
                .text_color(theme::muted())
                .child(fact("clock", &crew.elapsed))
                .child(fact("doc", &crew.files))
                .child(fact("crew", crew.size.letter())),
        )
        .child(
            button("summary-action", labelled(action, &Command::Open.keycap()))
                .h(px(34.0))
                .rounded(px(10.0))
                .border_1()
                .border_color(color)
                .text_size(size_of(13.0))
                .child(action)
                .child(keycap(Command::Open.keycap()))
                .on_click(cx.listener(|shell, _, window, cx| {
                    shell.session.open_selected_detail();
                    shell.sync_focus(window, cx);
                })),
        )
        .into_any_element()
}

fn pinned_notes_layer(
    notes: &[orbist_protocol::PinnedNoteView],
    cx: &mut Context<Shell>,
) -> Option<AnyElement> {
    orbist_trace::skip!("Pure pinned output notes overlay on the canvas");
    if notes.is_empty() {
        return None;
    }
    let items = notes.iter().map(|note| {
        let note_id = note.id.clone();
        let meta: Vec<String> = note
            .pr
            .iter()
            .cloned()
            .chain(note.files.iter().cloned())
            .chain(note.links.iter().cloned())
            .collect();
        div()
            .w(px(260.0))
            .p(px(12.0))
            .rounded(px(12.0))
            .bg(theme::raised())
            .border_1()
            .border_color(theme::hairline_strong())
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(div().text_size(size_of(13.0)).child(note.title.clone()))
                    .child(
                        button(
                            gpui::SharedString::from(format!("unpin-{}", note.id)),
                            tr!("Unpin").to_owned(),
                        )
                        .h(px(22.0))
                        .px(px(6.0))
                        .rounded(px(6.0))
                        .border_1()
                        .border_color(theme::hairline())
                        .text_size(size_of(10.5))
                        .text_color(theme::muted())
                        .child(tr!("Unpin"))
                        .on_click(cx.listener(
                            move |shell, _, window, cx| {
                                shell.unpin_note(&note_id, window, cx);
                            },
                        )),
                    ),
            )
            .child(
                div()
                    .text_size(size_of(12.0))
                    .text_color(theme::muted())
                    .child(note.summary.clone()),
            )
            .children(
                (!meta.is_empty()).then(|| mono(meta.join(" · "), 10.5).text_color(theme::quiet())),
            )
    });
    Some(
        div()
            .absolute()
            .top(px(24.0))
            .left(px(24.0))
            .flex()
            .flex_col()
            .gap(px(10.0))
            .children(items)
            .into_any_element(),
    )
}

pub fn view(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Stage rendering delegates recording events to the composer");
    let mate = shell.workspace.first_mate(shell.session.active());
    let crew: Vec<Crewmate> = mate
        .map_or_else(Vec::new, |mate| mate.crew.clone())
        .into_iter()
        .filter(|crew| crew.state != CrewState::Landed || !shell.landed_left(&crew.key))
        .collect();
    let selected = match shell.session.focus() {
        Focus::Crew(key) => Some(key.clone()),
        Focus::Composer | Focus::Overlay => None,
    };
    let chosen = crew
        .iter()
        .find(|crew| selected.as_deref() == Some(crew.key.as_str()))
        .cloned();
    let asking = crew
        .iter()
        .find(|crew| crew.state == CrewState::Asking)
        .map(|crew| crew.provider);
    let waiting = shell.waiting_count();
    let pinned_notes = shell.workspace.pinned_notes(shell.session.active());
    let scene = Scene {
        appearance: mate.and_then(|m| m.appearance),
        crew,
        selected,
        shell: cx.entity().downgrade(),
        changes: shell.changes.clone(),
    };
    let stage = div()
        .relative()
        .flex_none()
        .w(px(STAGE_WIDTH))
        .h(px(STAGE_HEIGHT))
        .child(orbit_view(shell, scene, cx))
        .child(
            div()
                .absolute()
                .top(px(514.))
                .left(px(100.))
                .w(px(560.))
                .child(super::provider::placement(shell, cx)),
        )
        .child(composer(shell, asking, waiting, cx));
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .child(stage)
        .children(pinned_notes_layer(&pinned_notes, cx))
        .children(chosen.map(|crew| summary(&crew, cx)))
        .into_any_element()
}
