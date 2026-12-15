use orbist_cloud::*;
#[derive(Default)]
pub struct PlatformLog(pub Vec<(Destination, Binding)>);

impl Platform for PlatformLog {
    fn ensure(&mut self, destination: Destination, binding: Binding) -> Result<Id, Reason> {
        self.0.push((destination, binding));
        Id::new(self.0.len() as u64)
    }
}
