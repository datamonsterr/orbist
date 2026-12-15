use std::{
    fmt::Debug,
    path::Path,
    process::{Command, ExitStatus},
};

use super::{Scrubbed, Scrubber};

use secrecy::{ExposeSecret, SecretString};

const SERVICE: &str = "orbist";

#[derive(Debug, thiserror::Error)]
#[error("the system keyring failed: {0}")]
pub struct VaultError(pub String);

pub trait Vault: Debug + Send + Sync {
    fn store(&self, name: &str, secret: &SecretString) -> Result<(), VaultError>;

    fn load(&self, name: &str) -> Result<Option<SecretString>, VaultError>;

    fn remove(&self, name: &str) -> Result<(), VaultError>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Keyring;

impl Keyring {
    fn entry(name: &str) -> Result<keyring::Entry, VaultError> {
        keyring::Entry::new(SERVICE, name).map_err(|error| failed(&error))
    }
}

fn failed(error: &keyring::Error) -> VaultError {
    VaultError(error.to_string())
}

impl Vault for Keyring {
    fn store(&self, name: &str, secret: &SecretString) -> Result<(), VaultError> {
        Self::entry(name)?
            .set_password(secret.expose_secret())
            .map_err(|error| failed(&error))
    }

    fn load(&self, name: &str) -> Result<Option<SecretString>, VaultError> {
        match Self::entry(name)?.get_password() {
            Ok(secret) => Ok(Some(SecretString::from(secret))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(failed(&error)),
        }
    }

    fn remove(&self, name: &str) -> Result<(), VaultError> {
        match Self::entry(name)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(failed(&error)),
        }
    }
}

pub struct ChildGrant<'a> {
    pub program: &'a Path,
    pub args: &'a [&'a str],
    pub variable: &'a str,
    pub reference: &'a str,
}

#[derive(Debug)]
pub struct ChildOutput {
    pub status: ExitStatus,
    pub stdout: Scrubbed,
    pub stderr: Scrubbed,
}

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum LaunchError {
    #[error("the requested child is outside the grant")]
    Denied,
    #[error("waiting for vault access")]
    WaitingForVault,
    #[error("the credential is missing or unusable")]
    Missing,
    #[error("the child could not run")]
    Failed,
}

impl ChildGrant<'_> {
    pub fn run(
        &self,
        vault: &dyn Vault,
        program: &Path,
        args: &[&str],
    ) -> Result<ChildOutput, LaunchError> {
        if !program.is_absolute()
            || self.program.as_os_str() != program.as_os_str()
            || self.args != args
            || self.variable.is_empty()
            || self.variable.contains(['=', '\0'])
            || self.reference.is_empty()
        {
            return Err(LaunchError::Denied);
        }
        let secret = vault
            .load(self.reference)
            .map_err(|_| LaunchError::WaitingForVault)?
            .filter(|value| {
                !value.expose_secret().is_empty() && !value.expose_secret().contains('\0')
            })
            .ok_or(LaunchError::Missing)?;
        let scrubber = Scrubber::new([secret.clone()]).map_err(|_| LaunchError::Failed)?;
        let output = Command::new(program)
            .args(args)
            .env_clear()
            .env(self.variable, secret.expose_secret())
            .output()
            .map_err(|_| LaunchError::Failed)?;
        Ok(ChildOutput {
            status: output.status,
            stdout: scrubber.text(&String::from_utf8_lossy(&output.stdout)),
            stderr: scrubber.text(&String::from_utf8_lossy(&output.stderr)),
        })
    }
}
