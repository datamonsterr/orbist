use crate::{audio::capture, dictation::Target};

use super::{
    Shell,
    common::{button, icon},
};
use crate::theme;
use capture::Recording;

use gpui::{
    AnyElement, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use gpui_component::input::{Input, InputState};
use orbist_engine::execution::DeviceVault;

pub(super) struct Dictation {
    base: Entity<InputState>,
    model: Entity<InputState>,
    key: Entity<InputState>,
    status: &'static str,
    pub(super) recording: Option<Recording>,
    busy: bool,
}

fn vault(shell: &Shell) -> Result<DeviceVault, &'static str> {
    orbist_trace::skip!("Resolve the device vault for this workspace");
    let folder = shell
        .sources()
        .dictation_folder()
        .ok_or_else(|| tr!("Cannot locate the dictation vault."))?;
    Ok(DeviceVault::new(&folder))
}

impl Dictation {
    pub fn new(window: &mut Window, cx: &mut Context<Shell>) -> Self {
        orbist_trace::skip!("Creates empty private input controls");
        Self {
            base: super::hinted("https://api.openai.com/v1", window, cx),
            model: super::hinted("whisper-1", window, cx),
            key: cx.new(|cx| {
                InputState::new(window, cx)
                    .masked(true)
                    .placeholder(tr!("Optional · blank keeps key for same URL"))
            }),
            status: "",
            recording: None,
            busy: false,
        }
    }

    pub fn settings(&self, cx: &mut Context<Shell>) -> AnyElement {
        orbist_trace::skip!("Settings display excludes stored keys");
        let rows = [
            (tr!("Base URL"), &self.base),
            (tr!("Model"), &self.model),
            (tr!("API key"), &self.key),
        ]
        .map(|(label, state)| {
            div()
                .flex()
                .items_center()
                .child(div().w(px(96.)).child(label))
                .child(div().flex_1().child(Input::new(state)))
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_lg()
            .bg(theme::surface())
            .child(super::boards::label(tr!("Dictation")).child(tr!("Dictation")))
            .children(rows)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        button("verify-dictation", tr!("Verify"))
                            .focusable()
                            .tab_stop(true)
                            .focus(|style| style.border_2().border_color(theme::accent()))
                            .on_action(cx.listener(|shell, _: &super::Open, window, cx| {
                                shell.verify_dictation(window, cx);
                                cx.stop_propagation();
                            }))
                            .px_3()
                            .py_1()
                            .bg(theme::hover())
                            .child(tr!("Verify"))
                            .on_click(cx.listener(|shell, _, window, cx| {
                                shell.verify_dictation(window, cx);
                            })),
                    )
                    .child(self.status),
            )
            .into_any_element()
    }

    pub fn control(&self, cx: &mut Context<Shell>) -> AnyElement {
        orbist_trace::skip!("Recording control reflects local state");
        let label = if self.recording.is_some() {
            tr!("Stop")
        } else if self.busy {
            tr!("Working…")
        } else {
            tr!("Record to cloud")
        };
        button("cloud-dictation", label)
            .px_2()
            .h(px(32.))
            .child(icon("mic", 16., theme::muted()))
            .child(label)
            .on_click(cx.listener(|shell, _, window, cx| shell.toggle_dictation(window, cx)))
            .into_any_element()
    }
}

fn append(draft: &str, text: &str) -> String {
    orbist_trace::skip!("Unsent composer text is private");
    let space = if draft.is_empty() || draft.ends_with(char::is_whitespace) {
        ""
    } else {
        " "
    };
    format!("{draft}{space}{text}")
}

impl Shell {
    pub(super) fn fill_dictation(&self, window: &mut Window, cx: &mut Context<Self>) {
        orbist_trace::skip!("Only show the saved endpoint and model");
        let d = &self.dictation;
        if d.base.read(cx).value().is_empty() && d.model.read(cx).value().is_empty() {
            let saved = vault(self).and_then(|v| Target::load(&v)).ok().flatten();
            let (base, model) = saved.map_or_else(
                || ("https://api.openai.com/v1".into(), "whisper-1".into()),
                |s| (s.base, s.model),
            );
            d.base
                .update(cx, |input, cx| input.set_value(base, window, cx));
            d.model
                .update(cx, |input, cx| input.set_value(model, window, cx));
        }
    }

    fn verify_dictation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        orbist_trace::skip!("Client records verification without input fields");
        let d = &mut self.dictation;
        if d.busy {
            return;
        }
        let mut target = Target {
            base: d.base.read(cx).value().to_string(),
            model: d.model.read(cx).value().to_string(),
            key: d.key.read(cx).value().trim().to_owned().into(),
        };
        d.key
            .update(cx, |input, cx| input.set_value("", window, cx));
        d.busy = true;
        d.status = tr!("Verifying…");
        cx.notify();
        let store = vault(self);
        let work = cx.background_spawn(async move { target.verify(&store?) });
        cx.spawn(async move |shell, cx| {
            let result = work.await;
            drop(shell.update(cx, |shell, cx| {
                shell.dictation.busy = false;
                shell.dictation.status = match result {
                    Ok(()) => tr!("Verified and saved on this computer."),
                    Err(error) => crate::locale::shown(error),
                };
                cx.notify();
            }));
        })
        .detach();
    }

    fn toggle_dictation(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        orbist_trace::event!("desktop.dictation_toggle");
        if self.dictation.recording.take().is_some() {
            cx.notify();
            return;
        }
        if self.dictation.busy || self.talk.recording.is_some() || self.talk.processing {
            return;
        }
        let start = || {
            let target = vault(self)
                .and_then(|v| Target::load(&v))?
                .ok_or_else(|| tr!("Configure dictation in Settings → General first."))?;
            let (recording, child) = capture::start()?;
            Ok::<_, &'static str>((target, recording, child))
        };
        let (target, recording, child) = match start() {
            Ok(run) => run,
            Err(error) => {
                self.set_notice(Some(crate::locale::shown(error).into()), cx);
                return;
            }
        };
        self.dictation.recording = Some(recording);
        self.dictation.busy = true;
        self.set_notice(None, cx);
        let project = self.session.active().to_owned();
        let capture = cx.background_spawn(async move { child.wait_with_output() });
        cx.spawn_in(window, async move |shell, cx| {
            let output = capture.await;
            if shell
                .update_in(cx, |shell, _, cx| {
                    shell.dictation.recording = None;
                    cx.notify();
                })
                .is_err()
            {
                return;
            }
            let result = cx
                .background_spawn(async move {
                    let output = output.map_err(|_| capture::NO_INPUT)?;
                    if !output.status.success() {
                        return Err(capture::NO_INPUT);
                    }
                    target.post(Some(&capture::wav(&output.stdout)?))
                })
                .await;
            drop(shell.update_in(cx, |shell, window, cx| {
                shell.finish_dictation(&project, result.as_deref().map_err(|&err| err), window, cx);
            }));
        })
        .detach();
    }

    fn finish_dictation(
        &mut self,
        project: &str,
        result: Result<&str, &'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        orbist_trace::event!("dictation.finished", "ok": result.is_ok());
        self.dictation.busy = false;
        match result {
            Ok(text) if project == self.session.active() => {
                let draft = append(&self.composer_text(cx), text);
                self.composer
                    .update(cx, |input, cx| input.set_value(draft, window, cx));
                self.set_notice(None, cx);
            }
            Ok(_) => self.set_notice(
                Some(tr!("Project changed. Dictation discarded.").into()),
                cx,
            ),
            Err(error) => self.set_notice(Some(crate::locale::shown(error).into()), cx),
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]
    use super::Shell;
    const KEY: &str = "sk-private-209-canary";
    #[gpui::test]
    fn editable_draft_and_private_input_stay_out_of_cards_and_cloud_sync(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::{
            fixture::FixtureWorkspace,
            ui::{self, Motion},
        };
        use std::rc::Rc;
        cx.update(ui::init);
        let (shell, cx) = cx.add_window_view(|window, cx| {
            Shell::new(
                Rc::new(FixtureWorkspace::managed()),
                Motion::Frozen(0.),
                window,
                cx,
            )
        });
        cx.update(|window, cx| {
            shell.update(cx, |shell, cx| {
                let cards = shell.cards();
                let sync =
                    serde_json::to_string(&shell.sources().cloud().expect("cloud")).expect("sync");
                shell.dictation.key.update(cx, |input, cx| {
                    input.set_value(KEY, window, cx);
                });
                let project = shell.session.active().to_owned();
                shell
                    .composer
                    .update(cx, |input, cx| input.set_value("existing", window, cx));
                shell.finish_dictation(&project, Ok("idea"), window, cx);
                assert_eq!(shell.composer_text(cx), ["existing", "idea"].join(" "));
                shell
                    .composer
                    .update(cx, |input, cx| input.set_value("edited", window, cx));
                assert_eq!(shell.composer_text(cx), "edited");
                assert_eq!(cards, shell.cards());
                assert!(!format!("{:?}", shell.cards()).contains(KEY));
                assert_eq!(
                    sync,
                    serde_json::to_string(&shell.sources().cloud()).expect("sync")
                );
                assert!(!sync.contains(KEY));
            });
        });
    }
}
