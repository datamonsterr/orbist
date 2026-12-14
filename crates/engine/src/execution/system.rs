use orbist_domain::recovery::EffectOutcome;
use orbist_fleet::Installer;

use super::effects::ExternalService;

pub struct SystemInstall<'a, I> {
    pub installer: &'a mut I,
    pub name: &'a str,
    pub version: &'a str,
}

impl<I: Installer> SystemInstall<'_, I> {
    fn verified(&self) -> Option<String> {
        self.installer
            .installed(self.name)
            .filter(|installed| installed == self.version)
    }
}

impl<I: Installer> ExternalService for SystemInstall<'_, I> {
    fn invoke(&mut self, _effect: &str, _operation: &str) -> Option<String> {
        if self.verified().is_none() {
            self.installer.install(self.name, self.version);
        }
        self.verified()
    }

    fn reconcile(&mut self, _effect: &str) -> (EffectOutcome, Option<String>) {
        match self.verified() {
            Some(version) => (EffectOutcome::ConfirmedSuccess, Some(version)),
            None => (EffectOutcome::ConfirmedNotApplied, None),
        }
    }
}
