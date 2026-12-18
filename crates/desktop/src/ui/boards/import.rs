use gpui::{AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Styled, div};
use gpui_component::checkbox::Checkbox;

use super::{Shell, card, field, label, outline, quiet, row, section, segmented, titled};
use crate::pages::{ImportPreview, Intent};
use crate::theme;

fn items(name: &str, values: impl ExactSizeIterator<Item = String>) -> AnyElement {
    const LIMIT: usize = 6;
    orbist_trace::skip!("Preview names and paths stay on screen only");
    let count = values.len();
    let mut list = div().flex().flex_col().flex_1().children(
        values
            .take(LIMIT)
            .map(|text| label(text.clone()).child(quiet(text))),
    );
    if count > LIMIT {
        let more = tr!("{count} more", count = count - LIMIT);
        list = list.child(label(more.clone()).child(quiet(more)));
    }
    let heading = format!("{name} ({count})");
    row(heading.clone())
        .child(heading)
        .child(list)
        .into_any_element()
}

fn review(preview: &ImportPreview) -> gpui::Div {
    orbist_trace::skip!("Render the service review without recording its contents");
    let omitted = tr!("Items omitted: {count}", count = preview.omitted);
    div()
        .child(
            row(preview.warning.clone())
                .text_color(theme::ember())
                .child(preview.warning.clone()),
        )
        .child(items(tr!("Files"), preview.files.iter().cloned()))
        .child(items(tr!("Profiles"), preview.profiles.iter().cloned()))
        .child(items(
            tr!("Tools"),
            preview
                .tools
                .iter()
                .map(|(name, version)| format!("{name} {version}")),
        ))
        .child(row(omitted.clone()).child(omitted))
}

pub(super) fn view(shell: &Shell, cx: &mut Context<Shell>) -> AnyElement {
    orbist_trace::skip!("Import controls render local paths and review state");
    let import = &shell.pages.import;
    let title = tr!("Import agent-home");
    let source = tr!("Source folder on this computer");
    let destination = tr!("New destination folder");
    let mut body = card()
        .child(row(title).child(segmented(
            title,
            vec![
                (tr!("Git checkout").into(), Intent::ImportLocal(false)),
                (
                    tr!("Mixed local installation").into(),
                    Intent::ImportLocal(true),
                ),
            ],
            usize::from(import.local),
            cx,
        )))
        .child(
            row(format!("{title} · {source}"))
                .child(titled(source, ""))
                .child(field(source, &shell.forms.import_source).flex_1()),
        )
        .child(
            row(format!("{title} · {destination}"))
                .child(titled(destination, ""))
                .child(field(destination, &shell.forms.import_destination).flex_1()),
        );
    if let Some(preview) = &import.preview {
        body = body.child(review(preview));
        if import.local {
            let ack = tr!("I understand the privacy risks");
            body = body.child(
                row(format!("{title} · {ack}")).child(
                    Checkbox::new("import-ack")
                        .debug_selector(move || ack.to_owned())
                        .label(ack)
                        .checked(import.acknowledged)
                        .on_change(cx.listener(|shell, _, window, cx| {
                            shell.run_setting(&Intent::ToggleImportAck, window, cx);
                        })),
                ),
            );
        }
    }
    let mut actions = row(format!("{title} · {}", tr!("Preview"))).child(outline(
        tr!("Preview"),
        tr!("Preview"),
        Intent::PreviewImportHome,
        cx,
    ));
    if import.preview.is_some() {
        actions = actions.child(outline(
            tr!("Cancel"),
            tr!("Cancel"),
            Intent::ClearImportPreview,
            cx,
        ));
    }
    actions = if import.ready() {
        actions.child(outline(
            tr!("Import"),
            tr!("Import"),
            Intent::ImportHome,
            cx,
        ))
    } else {
        actions.child(
            label(tr!("Import disabled"))
                .opacity(0.45)
                .child(tr!("Import")),
        )
    };
    body = body.child(actions);
    if let Some(result) = &import.result {
        let (message, color) = match result {
            Ok(path) => (tr!("Imported to {path}", path = path), theme::accent()),
            Err(reason) => (reason.clone(), theme::lava()),
        };
        body = body.child(row(message.clone()).text_color(color).child(message));
    }
    section(title, body)
}
