use futures_util::StreamExt;
use tokio::sync::{mpsc::WeakUnboundedSender, oneshot};
use zbus::{Connection, Proxy, zvariant::OwnedFd};

use super::Report;

async fn delay(manager: &Proxy<'_>) -> zbus::Result<OwnedFd> {
    orbist_trace::skip!("Logind bounds the delay until the checkpoint is durable");
    manager
        .call("Inhibit", &("sleep", "Orbist", "Save active work", "delay"))
        .await
}

pub(super) async fn listen(sender: WeakUnboundedSender<Report>) -> zbus::Result<()> {
    orbist_trace::skip!("Service records suspension when it receives the notification");
    let bus = Connection::system().await?;
    let manager = Proxy::new(
        &bus,
        "org.freedesktop.login1",
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
    )
    .await?;
    let mut signals = manager.receive_signal("PrepareForSleep").await?;
    let mut lock = Some(delay(&manager).await?);
    while let Some(signal) = signals.next().await {
        let Some(reports) = sender.upgrade() else {
            break;
        };
        if signal.body().deserialize::<bool>()? {
            let (ready, received) = oneshot::channel();
            if reports.send(Report::BeforeSleep(ready)).is_err() {
                break;
            }
            let _ = tokio::time::timeout(std::time::Duration::from_secs(10), received).await;
            drop(lock.take());
        } else if lock.is_none() {
            lock = Some(delay(&manager).await?);
        }
    }
    Ok(())
}
