use futures_util::StreamExt;
use zbus::{Connection, Proxy, zvariant::OwnedFd};

async fn delay(manager: &Proxy<'_>) -> zbus::Result<OwnedFd> {
    orbist_trace::skip!("Logind bounds the delay until the checkpoint is durable");
    manager
        .call("Inhibit", &("sleep", "Orbist", "Save active work", "delay"))
        .await
}

pub(crate) async fn listen(mut capture: impl AsyncFnMut() -> bool) -> zbus::Result<()> {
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
        if signal.body().deserialize::<bool>()? {
            if !capture().await {
                break;
            }
            drop(lock.take());
        } else if lock.is_none() {
            lock = Some(delay(&manager).await?);
        }
    }
    Ok(())
}
