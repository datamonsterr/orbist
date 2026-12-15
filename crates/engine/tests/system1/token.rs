pub fn provision(data: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(data.join("vault"))?;
    std::fs::write(data.join("vault/test-provider"), "fixture-token")?;
    std::fs::write(
        data.join(orbist_engine::execution::provider::BINDINGS),
        serde_json::json!({"version":1,"bindings":[{
            "target":"cheapest_slotted","destination":"https://example.invalid/v1",
            "model":"tiny","slot":"test","key":"test-provider","revision":1,"estimated_micros":1
        }]})
        .to_string(),
    )
}
