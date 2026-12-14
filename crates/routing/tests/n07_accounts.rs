use orbist_routing::forecast::{Quota, Subscription, plan};

#[test]
#[ignore = "pending N07-E27"]
fn prefer_headroom_before_id() {
    let low = Subscription {
        account: "alpha",
        quota: Quota::Fresh(40),
        resets_in: Some(300),
    };
    let high = Subscription {
        account: "beta",
        quota: Quota::Fresh(90),
        ..low
    };
    for subscriptions in [[low, high], [high, low]] {
        assert_eq!(plan(40, &subscriptions), Ok("beta"));
    }
}
