use super::Shell;
use super::common::button;
use crate::theme;
use gpui::{
    AnyElement, Context, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
};
use orbist_routing::placement::{Placement, recommend};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

#[derive(Default)]
pub(super) struct Cloud {
    selected: Option<&'static str>,
    channel: Option<(Sender<String>, Receiver<String>)>,
    status: String,
    owner: String,
    ran: bool,
}

fn invoke(provider: &str, prompt: &str, updates: &Sender<String>) -> std::io::Result<()> {
    orbist_trace::skip!("CLI messages and relay contents stay private");
    let mut child = Command::new("python3")
        .args([
            "-I",
            "-u",
            "-c",
            include_str!("../../../../scripts/cloud/session.py"),
            provider,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    if let Some(mut input) = child.stdin.take() {
        input.write_all(prompt.as_bytes())?;
    }
    if let Some(output) = child.stdout.take() {
        for line in BufReader::new(output).lines() {
            if updates.send(line?).is_err() {
                break;
            }
        }
    }
    if !child.wait()?.success() {
        return Err(std::io::Error::other("provider bridge stopped"));
    }
    Ok(())
}

fn connect(provider: &'static str) -> (Sender<String>, Receiver<String>) {
    orbist_trace::event!("desktop.cloud_selected", "provider": provider);
    let (send, input) = mpsc::channel::<String>();
    let (updates, output) = mpsc::channel();
    std::thread::spawn(move || {
        loop {
            let text = match input.recv_timeout(Duration::from_secs(10)) {
                Ok(text) => text,
                Err(mpsc::RecvTimeoutError::Timeout) if provider == "Claude" => String::new(),
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            if invoke(provider, &text, &updates).is_err()
                && updates
                    .send("Blocked · check Python 3 and CLI installation".into())
                    .is_err()
            {
                break;
            }
        }
    });
    (send, output)
}

impl Cloud {
    pub(super) fn send(&mut self, mate: &str, text: &str) -> Option<bool> {
        orbist_trace::skip!("Provider queue contains private input");
        let provider = self.selected.filter(|_| self.owner == mate)?;
        let (queue, _) = self.channel.get_or_insert_with(|| connect(provider));
        self.status = "Queued".into();
        Some(queue.send(text.to_owned()).is_ok())
    }

    pub(super) fn pump(&mut self) -> bool {
        orbist_trace::skip!("Frequent provider status refresh");
        if let Some((_, output)) = &self.channel
            && let Ok(next) = output.try_recv()
        {
            if next == "session confirmed" {
                self.ran = true;
            } else {
                self.status = next;
            }
            return true;
        }
        false
    }
}

pub(super) fn placement(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Render placement controls without recording the draft");
    let cloud = &shell.provider;
    let selected = cloud
        .selected
        .filter(|_| shell.session.active() == cloud.owner);
    let advice = match recommend(shell.session.draft()) {
        Placement::Device => "Device for local tools, caches or decisions",
        Placement::Cloud => "Cloud for independent work",
    };
    let choices = [
        ("Device", None),
        ("Cloud · Claude", Some("Claude")),
        ("Cloud · Codex", Some("Codex")),
    ];
    let row = div()
        .flex()
        .gap(px(10.))
        .items_center()
        .child(advice)
        .children(choices.map(|(label, provider)| {
            button(label, label)
                .text_color(if selected == provider {
                    theme::accent()
                } else {
                    theme::text()
                })
                .on_click(cx.listener(move |shell, _, _, cx| {
                    shell.provider = Cloud {
                        channel: provider.map(connect),
                        selected: provider,
                        owner: shell.session.active().to_owned(),
                        ..Cloud::default()
                    };
                    cx.notify();
                }))
        }));
    div()
        .flex()
        .flex_col()
        .items_center()
        .text_size(px(12.))
        .text_color(theme::muted())
        .child(row)
        .children(selected.map(|provider| {
            let boundary = if provider == "Claude" {
                "provider sandbox · gated hooks fail closed"
            } else {
                "provider sandbox · no Orbist hooks"
            };
            let status = if cloud.status.is_empty() {
                "Uses configured GitHub checkout".to_owned()
            } else {
                cloud.status.clone()
            };
            let prefix = if cloud.ran { "ran in " } else { "" };
            div()
                .child(format!(
                    "{prefix}{provider} cloud · {boundary} · device verification"
                ))
                .child(div().child(status))
        }))
        .into_any_element()
}
