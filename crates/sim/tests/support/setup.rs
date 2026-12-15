use orbist_engine::setup::*;

#[derive(Default)]
pub struct Packages(pub Vec<(String, String)>);
impl HostPackageManager for Packages {
    fn installed(&self, name: &str) -> Option<String> {
        self.0.iter().find(|p| p.0 == name).map(|p| p.1.clone())
    }
    fn install(&mut self, name: &str, version: &str) -> Result<(), SetupError> {
        self.0.push((name.into(), version.into()));
        Ok(())
    }
}
pub fn tool() -> SetupStep {
    SetupStep::LocalTool {
        id: "tool".into(),
        name: "fmt".into(),
        version: "2".into(),
        sha256: sha256_bytes(b"formatter"),
        content: b"formatter".to_vec(),
    }
}
pub fn system() -> SetupStep {
    SetupStep::HostPackage {
        id: "host".into(),
        name: "lib".into(),
        version: "1".into(),
    }
}
