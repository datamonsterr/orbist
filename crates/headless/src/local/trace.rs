use std::{
    io,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::{broadcast, mpsc},
    time::timeout,
};

use super::{Call, write};

pub(super) use orbist_trace::HANDSHAKE_SENTINEL;
use orbist_trace::{HANDSHAKE_ACK, HANDSHAKE_MAGIC};

const IO_TIMEOUT: Duration = Duration::from_secs(5);

fn loss(reason: &str, dropped: Option<u64>) -> Value {
    orbist_trace::skip!("The caller sends trace.loss directly to the lagging subscriber");
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    json!({
        "event": "trace.loss",
        "fields": { "reason": reason, "dropped": dropped },
        "pid": std::process::id(),
        "ts_ms": ts_ms,
    })
}

async fn send(stream: &mut (impl AsyncWrite + Unpin), frame: &Value) -> io::Result<()> {
    orbist_trace::skip!("Recording each send would feed the trace stream back into itself");
    timeout(IO_TIMEOUT, async {
        write(stream, frame).await?;
        stream.flush().await
    })
    .await
    .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
}

async fn accept(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
) -> io::Result<broadcast::Receiver<Value>> {
    orbist_trace::skip!("The desktop records handshake outcomes without wire data");
    let mut magic = [0u8; HANDSHAKE_MAGIC.len()];
    timeout(IO_TIMEOUT, stream.read_exact(&mut magic))
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
    if magic != *HANDSHAKE_MAGIC {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let events = orbist_trace::subscribe();
    timeout(IO_TIMEOUT, async {
        stream.write_all(HANDSHAKE_ACK).await?;
        stream.flush().await
    })
    .await
    .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
    Ok(events)
}

pub(super) async fn serve(
    mut stream: impl AsyncRead + AsyncWrite + Unpin,
    calls: mpsc::Sender<Call>,
) {
    orbist_trace::skip!("Tracing the forwarding loop would recursively broadcast its own events");
    let Ok(mut events) = accept(&mut stream).await else {
        return;
    };
    let mut peer = [0u8; 1];
    loop {
        let frame = tokio::select! {
            () = calls.closed() => return,
            read = stream.read(&mut peer) => {
                drop(read);
                return;
            }
            received = events.recv() => match received {
                Ok(event) => event,
                Err(broadcast::error::RecvError::Lagged(dropped)) => loss("broadcast_lag", Some(dropped)),
                Err(broadcast::error::RecvError::Closed) => return,
            },
        };
        if send(&mut stream, &frame).await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use orbist_protocol::LocalRequest;
    use serde_json::Value;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        time::timeout,
    };

    use crate::local;
    use orbist_trace::{FRAME_LIMIT, HANDSHAKE_ACK, HANDSHAKE_MAGIC, HANDSHAKE_SENTINEL};

    async fn read_until(
        stream: &mut (impl tokio::io::AsyncRead + Unpin),
        predicate: impl Fn(&Value) -> bool,
    ) -> Result<Value, Box<dyn std::error::Error>> {
        timeout(Duration::from_secs(3), async {
            loop {
                let frame: Value = local::read_within(stream, FRAME_LIMIT).await?;
                if predicate(&frame) {
                    return Ok::<Value, std::io::Error>(frame);
                }
            }
        })
        .await?
        .map_err(Into::into)
    }

    #[tokio::test]
    async fn dropped_service_replies_close_their_request() -> Result<(), Box<dyn std::error::Error>>
    {
        let mut events = orbist_trace::subscribe();
        let (calls, mut received) = tokio::sync::mpsc::channel(1);
        let (reply, answered) = tokio::sync::oneshot::channel();
        let request = LocalRequest::Stop {
            task: "dropped-call".into(),
        };
        let call = (request, reply, local::Caller::owner());
        let (result, ()) = tokio::join!(local::dispatch(&calls, call, answered), async {
            drop(received.recv().await);
        });
        assert!(result.is_none());
        let mut rows = std::iter::from_fn(|| events.try_recv().ok());
        let start = rows
            .find(|row| row["fields"]["task"] == "dropped-call")
            .ok_or("missing stop request")?;
        let id = &start["fields"]["request_id"];
        assert!(rows.any(|row| row["event"] == "service.reply"
            && row["fields"]["request_id"] == *id
            && row["fields"]["outcome"] == "interrupted"));
        Ok(())
    }

    #[tokio::test]
    async fn handshake_rejects_bad_magic_and_streams_events()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let (_sender, _calls) = local::listen(dir.path(), None)?;

        let mut bad = local::platform::connect(dir.path()).await?;
        bad.write_u32(HANDSHAKE_SENTINEL).await?;
        bad.write_all(b"wrong-magic-byte").await?;
        let mut byte = [0u8; 1];
        assert_eq!(
            timeout(Duration::from_secs(2), bad.read(&mut byte)).await??,
            0
        );

        let mut stream = local::platform::connect(dir.path()).await?;
        stream.write_u32(HANDSHAKE_SENTINEL).await?;
        stream.write_all(HANDSHAKE_MAGIC).await?;
        let mut ack = [0u8; HANDSHAKE_ACK.len()];
        timeout(Duration::from_secs(2), stream.read_exact(&mut ack)).await??;
        assert_eq!(ack, *HANDSHAKE_ACK);

        orbist_trace::event!("local.trace.ping", "tag": "ok");
        let frame = read_until(&mut stream, |v| v["event"] == "local.trace.ping").await?;
        assert_eq!(frame["fields"]["tag"], "ok");
        assert_eq!(frame["pid"], u64::from(std::process::id()));

        let (mut client, mut server) = tokio::io::duplex(64);
        client.write_u32(HANDSHAKE_SENTINEL).await?;
        client.write_all(HANDSHAKE_MAGIC).await?;
        assert!(
            local::read_within::<LocalRequest>(&mut server, local::LIMIT)
                .await
                .is_err()
        );
        Ok(())
    }
}
