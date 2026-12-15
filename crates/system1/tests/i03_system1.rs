use orbist_system1::*;
#[test]
fn compute_net_savings() {
    let d = savings(&"a".repeat(480), &"é".repeat(80));
    assert_eq!(d.saved, 80);
    let s = Spend {
        input: Some(8),
        output: Some(4),
        usd_micros: Some(5),
    };
    assert_eq!(net(&d, &[s]), Some(68));
    assert_eq!(net(&d, &[s; 10]), Some(-40));
    assert_eq!(net(&d, &[Spend::default()]), None);
}
