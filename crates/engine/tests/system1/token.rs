use orbist_engine::execution::{DeviceVault, Vault};

pub fn credential(data: &std::path::Path, token: Option<&str>) -> std::io::Result<()> {
    let vault = DeviceVault::new(data);
    match token {
        Some(value) => vault.store("test-provider", &value.into()),
        None => vault.remove("test-provider"),
    }
    .map_err(std::io::Error::other)
}

pub fn provision(data: &std::path::Path) -> std::io::Result<()> {
    credential(data, Some("fixture-token"))?;
    std::fs::write(
        data.join(orbist_engine::execution::provider::BINDINGS),
        serde_json::json!({"version":1,"bindings":[{
            "target":"cheapest_slotted","destination":"https://example.invalid/v1",
            "model":"tiny","slot":"test","key":"test-provider","revision":1,"estimated_micros":1
        }]})
        .to_string(),
    )
}
