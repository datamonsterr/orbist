use std::sync::mpsc::{Sender, channel};

use notify_rust::Notification;

use crate::model::Notice;

fn posted(notice: &Notice, clicked: &Sender<String>) {
    let notice = notice.clone();
    let clicked = clicked.clone();
    std::thread::spawn(move || {
        let shown = Notification::new()
            .appname("Orbist")
            .summary("Orbist")
            .body(&notice.text)
            .action("default", tr!("Open"))
            .show();
        match shown {
            #[cfg(not(target_os = "macos"))]
            Ok(handle) => handle.wait_for_action(|action| {
                if action == "default" {
                    let _closed = clicked.send(notice.id);
                }
            }),
            #[cfg(target_os = "macos")]
            Ok(_) => drop(clicked),
            Err(error) => eprintln!("Cannot show the notification: {error}"),
        }
    });
}

pub fn notifier() -> (
    impl Fn(&Notice) + 'static,
    impl Fn() -> Option<String> + 'static,
) {
    let (send, receive) = channel();
    (
        move |notice: &Notice| posted(notice, &send),
        move || receive.try_recv().ok(),
    )
}
