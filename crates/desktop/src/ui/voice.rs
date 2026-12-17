use gpui::{
    AnyElement, AppContext, Context, Focusable, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use orbist_protocol::Capture;

use super::Shell;
use super::common::{button, icon, keycap, size_of};
use crate::audio::local::{self, Recording};
use crate::flows::Download;
use crate::theme;

#[derive(Default)]
pub(super) struct Talk {
    music: crate::audio::Music,
    download: Option<Download>,
    progress: Option<std::sync::mpsc::Receiver<Download>>,
    pub(super) recording: Option<Box<dyn Recording>>,
    pub(super) processing: bool,
    pub(super) spoken: bool,
}

impl Shell {
    pub(super) fn model_status(&self) -> crate::flows::Voice {
        orbist_trace::skip!("Settings display the latest model transfer state");
        let mut voice = self.sources().voice();
        if let Some(state) = &self.talk.download {
            voice.download = state.clone();
        }
        voice
    }

    pub(super) fn download_model(&mut self, cx: &mut Context<Self>) {
        orbist_trace::skip!("The model worker traces start and completion");
        if let Some(path) = self.workspace.voice_model()
            && self.talk.progress.is_none()
        {
            self.talk.download = Some(Download::Running(0));
            self.talk.progress = Some(crate::audio::download(path));
            cx.notify();
        }
    }

    pub(super) fn update_audio(&mut self, window: &Window, cx: &mut Context<Self>) {
        orbist_trace::skip!("Poll model progress and synchronize ambient music with window focus");
        if let Some(progress) = &self.talk.progress
            && let Some(state) = progress.try_iter().last()
        {
            if !matches!(state, Download::Running(_)) {
                self.talk.progress = None;
            }
            self.talk.download = Some(state);
            cx.notify();
        }
        let voice = self.sources().voice();
        let prefs = self.sources().appearance();
        let play = voice.music
            && voice.chime() > 0
            && self.talk.recording.is_none()
            && self.dictation.recording.is_none()
            && (!prefs.pause_when_away || window.is_window_active());
        self.talk
            .music
            .update(play.then_some((voice.volume, prefs.style)));
    }

    pub(super) fn talk_control(&self, cx: &mut Context<Self>) -> AnyElement {
        orbist_trace::skip!("Render static recording labels even with motion disabled");
        let mut controls = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(size_of(12.));
        if self.talk.processing {
            return controls.child(tr!("Transcribing…")).into_any_element();
        }
        if self.talk.recording.is_some() {
            controls = controls.child(tr!("Recording")).child(
                button("abandon", tr!("Abandon recording, Alt+B"))
                    .child(tr!("Abandon"))
                    .on_click(cx.listener(|shell, _, _, cx| shell.abandon(cx))),
            );
        }
        let toggle = if self.talk.recording.is_some() {
            button("talk", tr!("Accept recording, Alt+M")).child(tr!("Accept"))
        } else {
            button("talk", tr!("Talk, Alt+M"))
                .size(px(32.))
                .rounded_full()
                .child(icon("mic", 16., theme::muted()))
        };
        controls
            .child(keycap(tr!("Alt M").to_owned()))
            .child(
                toggle.on_click(cx.listener(|shell, _, window, cx| shell.toggle_talk(window, cx))),
            )
            .into_any_element()
    }

    pub(super) fn abandon(&mut self, cx: &mut Context<Self>) {
        orbist_trace::event!("desktop.recording_abandoned");
        self.talk.recording = None;
        cx.notify();
    }

    pub(super) fn check_microphone(&mut self, cx: &mut Context<Self>) {
        orbist_trace::skip!("Check for early recorder exit including denied permissions");
        if self.talk.recording.as_mut().is_some_and(|mic| mic.failed()) {
            self.talk.recording = None;
            self.set_notice(Some(local::MIC_ERROR.to_owned()), cx);
        }
    }

    pub fn begin_recording(
        &mut self,
        recording: Result<Box<dyn Recording>, &'static str>,
        cx: &mut Context<Self>,
    ) {
        orbist_trace::event!("desktop.recording_started","ok":recording.is_ok());
        match recording {
            Ok(mic) => {
                self.talk.recording = Some(mic);
                self.set_notice(None, cx);
            }
            Err(reason) => self.set_notice(Some(reason.to_owned()), cx),
        }
    }

    pub fn toggle_talk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        orbist_trace::skip!("Recording start and capture submission record their own outcomes");
        if self.talk.processing || self.dictation.recording.is_some() {
            return;
        }
        let Some(model) = self.workspace.voice_model() else {
            return;
        };
        let Some(mic) = self.talk.recording.take() else {
            if !model.exists() {
                self.set_notice(
                    Some(
                        tr!("Download the voice model in Settings → Appearance first.").to_owned(),
                    ),
                    cx,
                );
                return;
            }
            self.begin_recording(local::start(), cx);
            return;
        };
        let mate = self.session.active().to_owned();
        self.talk.processing = true;
        cx.notify();
        let task = cx.background_spawn(async move { mic.finish(&model) });
        cx.spawn_in(window, async move |shell, cx| {
            let result = task.await;
            let _update = shell.update_in(cx, |shell, window, cx| {
                shell.talk.processing = false;
                cx.notify();
                if shell.session.active() != mate {
                    shell.set_notice(
                        Some(tr!("Conversation changed. Recording discarded.").to_owned()),
                        cx,
                    );
                    return;
                }
                match result {
                    Ok(capture) => shell.transcript(&capture, window, cx),
                    Err(reason) => shell.set_notice(Some(reason.to_owned()), cx),
                }
            });
        })
        .detach();
    }

    fn transcript(&mut self, capture: &Capture, window: &mut Window, cx: &mut Context<Self>) {
        orbist_trace::skip!("Transcript is private until submitted");
        let (text, notice) = match capture {
            Capture::Spoken(text) if !text.trim().is_empty() => {
                self.talk.spoken = true;
                (
                    text.as_str(),
                    tr!("Review the recording and press Enter to submit."),
                )
            }
            Capture::FailedTranscription { partial } => (
                partial.as_str(),
                tr!("Transcription failed. Check whisper-cli and retry Talk."),
            ),
            _ => ("", tr!("No speech detected. Retry Talk or type your ask.")),
        };
        let mut draft = self.composer_text(cx);
        if !text.trim().is_empty() {
            if !draft.is_empty() {
                draft.push(' ');
            }
            draft.push_str(text.trim());
            self.composer
                .update(cx, |input, cx| input.set_value(draft.clone(), window, cx));
        }
        match capture {
            Capture::FailedTranscription { .. } => {
                self.workspace.capture(
                    self.session.active(),
                    Capture::FailedTranscription { partial: draft },
                );
            }
            Capture::Silence => {
                self.workspace
                    .capture(self.session.active(), Capture::Silence);
            }
            _ => {}
        }
        self.set_notice(Some(notice.to_owned()), cx);
        self.composer.focus_handle(cx).focus(window, cx);
    }
}
