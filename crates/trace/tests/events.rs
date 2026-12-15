use serde_json::json;
use tokio::sync::broadcast::error::TryRecvError;

#[test]
fn subscribers() -> Result<(), Box<dyn std::error::Error>> {
    assert!(!orbist_trace::enabled());
    let mut receiver = orbist_trace::subscribe();
    let second = orbist_trace::subscribe();
    let thread = std::thread::spawn(|| {
        orbist_trace::event!("hello", "data": [1 + 2, null], "nested": {"password":"planted"});
    });
    assert!(thread.join().is_ok());
    let event = receiver.try_recv()?;
    assert_eq!(event["pid"], std::process::id());
    assert!(event["ts_ms"].is_u64());
    assert_eq!(event["event"], "hello");
    assert_eq!(
        event["fields"],
        json!({"data":[3,null],"nested":{"password":"[redacted]"}})
    );
    drop(second);
    for _ in 0..129 {
        orbist_trace::event!("tick");
    }
    assert_eq!(receiver.try_recv(), Err(TryRecvError::Lagged(1)));
    assert_eq!(receiver.try_recv()?["fields"], json!({}));
    drop(receiver);
    assert!(!orbist_trace::enabled());
    let mut called = false;
    orbist_trace::event!("disabled", "value": std::mem::replace(&mut called, true));
    assert!(!called);
    Ok(())
}
