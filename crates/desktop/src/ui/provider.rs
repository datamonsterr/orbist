use super::Shell;
use super::common::button;
use crate::provider_cli::connect;
use crate::theme;
use gpui::{
    AnyElement, Context, IntoElement, ParentElement, StatefulInteractiveElement, Styled, div, px,
};
use orbist_routing::placement::{Placement, recommend};
use std::sync::mpsc::{Receiver, Sender};
#[derive(Default)]
pub(super) struct Cloud {
    selected: Option<&'static str>,
    channel: Option<(Sender<String>, Receiver<String>)>,
    status: String,
    owner: String,
    ran: bool,
}

impl Cloud {
    pub(super) fn send(&mut self, mate: &str, text: &str) -> Option<bool> {
        orbist_trace::skip!("Provider queue contains private input");
        let provider = self.selected.filter(|_| self.owner == mate)?;
        let (queue, _) = self.channel.get_or_insert_with(|| connect(provider));
        self.status = tr!("Queued").into();
        Some(queue.send(text.to_owned()).is_ok())
    }

    pub(super) fn pump(&mut self) -> bool {
        orbist_trace::skip!("Frequent provider status refresh");
        if let Some((_, output)) = &self.channel
            && let Ok(next) = output.try_recv()
        {
            if next == "session_confirmed" {
                self.ran = true;
            } else {
                self.status = if let Some(branch) = next.strip_prefix("verified=") {
                    tr!("Device diff checked · {branch}", branch = branch)
                } else if let Some(id) = next.strip_prefix("gate=") {
                    tr!("Approval requested · /allow {id} within 20s", id = id)
                } else {
                    rust_i18n::t!(next.as_str()).into_owned()
                };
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
        Placement::Device => tr!("Device for local tools, caches or decisions"),
        Placement::Cloud => tr!("Cloud for independent work"),
    };
    let choices = [
        (tr!("Device"), None),
        (tr!("Cloud · Claude"), Some("Claude")),
        (tr!("Cloud · Codex"), Some("Codex")),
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
                tr!("provider sandbox · gated hooks fail closed")
            } else {
                tr!("provider sandbox · no Orbist hooks")
            };
            let status = if cloud.status.is_empty() {
                tr!("Uses configured GitHub checkout").to_owned()
            } else {
                cloud.status.clone()
            };
            let title = if cloud.ran {
                tr!("ran in {provider} cloud", provider = provider)
            } else {
                tr!("{provider} cloud", provider = provider)
            };
            div()
                .child(tr!(
                    "{title} · {boundary} · device verification",
                    title = title,
                    boundary = boundary
                ))
                .child(div().child(status))
        }))
        .into_any_element()
}
