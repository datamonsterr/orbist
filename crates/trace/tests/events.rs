use serde_json::json;
use tokio::sync::broadcast::error::TryRecvError;

#[test]
fn subscribers() -> Result<(), Box<dyn std::error::Error>> {
    assert!(!orbist_trace::enabled());
    let mut receiver = orbist_trace::subscribe();
    orbist_trace::skip!("The draft is still private to the editor");
    assert_eq!(receiver.try_recv(), Err(TryRecvError::Empty));
    let second = orbist_trace::subscribe();
    let thread = std::thread::spawn(|| {
        orbist_trace::event!("hello", "data": [1 + 2, null], "nested": {"password":"planted"});
    });
    assert!(thread.join().is_ok());
    let event = receiver.try_recv()?;
    assert_eq!(event["pid"], std::process::id());
    assert!(event["ts_ms"].is_u64());
    assert_eq!(event["event"], "hello");
    assert_eq!(event["fields"]["data"], json!([3, null]));
    assert_eq!(event["fields"]["nested"]["password"], "[redacted]");
    assert!(
        event["fields"]["site"]
            .as_str()
            .is_some_and(|s| s.contains("events.rs:"))
    );
    assert!(event["fields"]["thread"].is_string());
    drop(second);
    for _ in 0..129 {
        orbist_trace::event!("tick");
    }
    assert_eq!(receiver.try_recv(), Err(TryRecvError::Lagged(1)));
    assert_eq!(receiver.try_recv()?["event"], "tick");
    drop(receiver);
    assert!(!orbist_trace::enabled());
    let mut called = false;
    orbist_trace::event!("disabled", "value": std::mem::replace(&mut called, true));
    assert!(!called);
    Ok(())
}
