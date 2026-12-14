use gpui::{IntoElement, ParentElement, Styled, div, px};

use crate::theme;

pub fn steps(share: u8) -> impl IntoElement {
    div()
        .flex()
        .justify_end()
        .gap(px(3.0))
        .children((0..10_u8).map(|step| {
            div()
                .w(px(12.0))
                .h(px(17.0))
                .rounded(px(3.0))
                .bg(if step < share / 10 {
                    theme::accent()
                } else {
                    theme::hover()
                })
        }))
}
