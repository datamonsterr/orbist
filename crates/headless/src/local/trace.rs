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

pub(super) const HANDSHAKE_SENTINEL: u32 = u32::MAX;
pub(super) const HANDSHAKE_MAGIC: &[u8; 16] = b"orbist-trace-v1\0";
pub(super) const HANDSHAKE_ACK: &[u8; 16] = b"orbist-trace-ok\0";
pub(super) const FRAME_LIMIT: usize = 256 << 10;
const IO_TIMEOUT: Duration = Duration::from_secs(5);

fn loss(reason: &str, dropped: Option<u64>) -> Value {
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
    let fallback;
    let payload = if serde_json::to_vec(frame).is_ok_and(|bytes| bytes.len() > FRAME_LIMIT) {
        fallback = loss("frame_limit", None);
        &fallback
    } else {
        frame
    };
    timeout(IO_TIMEOUT, async {
        write(stream, payload).await?;
        stream.flush().await
    })
    .await
    .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
}

async fn accept(
    stream: &mut (impl AsyncRead + AsyncWrite + Unpin),
) -> io::Result<broadcast::Receiver<Value>> {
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

    use super::{FRAME_LIMIT, HANDSHAKE_ACK, HANDSHAKE_MAGIC, HANDSHAKE_SENTINEL};
    use crate::local;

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
    async fn handshake_streams_ping_and_rejects_bad_magic() -> Result<(), Box<dyn std::error::Error>>
    {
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

    #[tokio::test]
    async fn broadcast_lag_emits_trace_loss() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let (_sender, _calls) = local::listen(dir.path(), None)?;
        let mut stream = local::platform::connect(dir.path()).await?;
        stream.write_u32(HANDSHAKE_SENTINEL).await?;
        stream.write_all(HANDSHAKE_MAGIC).await?;
        let mut ack = [0u8; HANDSHAKE_ACK.len()];
        timeout(Duration::from_secs(2), stream.read_exact(&mut ack)).await??;
        assert_eq!(ack, *HANDSHAKE_ACK);
        for index in 0..200u32 {
            orbist_trace::event!("local.trace.burst", "index": index);
        }
        let loss = read_until(&mut stream, |v| {
            v["event"] == "trace.loss" && v["fields"]["reason"] == "broadcast_lag"
        })
        .await?;
        assert!(loss["fields"]["dropped"].as_u64().is_some_and(|n| n > 0));
        Ok(())
    }
}
