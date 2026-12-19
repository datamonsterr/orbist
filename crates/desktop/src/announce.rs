use std::sync::mpsc::{Sender, channel};

use notify_rust::Notification;

use crate::model::Notice;

fn posted(notice: &Notice, clicked: &Sender<String>) {
    orbist_trace::skip!("Sound is handled separately from the private system notification");
    let notice = notice.clone();
    let clicked = clicked.clone();
    std::thread::spawn(move || {
        let mut notification = Notification::new();
        #[cfg(all(unix, not(target_os = "macos")))]
        notification.hint(notify_rust::Hint::SuppressSound(true));
        let shown = notification
            .appname("Orbist")
            .summary("Orbist")
            .body(&notice.text)
            .action("default", tr!("Open"))
            .show();
        match shown {
            Ok(handle) => handle.wait_for_action(|action| {
                if action == "default" {
                    let _closed = clicked.send(notice.id);
                }
            }),
            Err(error) => orbist_trace::err!("Cannot show the notification: {error}"),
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
