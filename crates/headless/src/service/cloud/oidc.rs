use orbist_cloud::{HttpOidc, Https, Issuer, Loopback, OidcClient, OidcProvider, Reason, Secrets};
use orbist_engine::execution::{DeviceVault, Vault};
use secrecy::{ExposeSecret, SecretString};
use std::{io, path::Path, sync::Arc};
use zeroize::Zeroizing;

struct Credentials(DeviceVault);

impl Secrets for Credentials {
    fn secret(&self, name: &str) -> Result<Zeroizing<String>, Reason> {
        orbist_trace::skip!("Reads a device-bound OAuth secret");
        self.0
            .load(name)
            .map_err(|_| Reason::Denied)?
            .map(|secret| Zeroizing::new(secret.expose_secret().to_owned()))
            .ok_or(Reason::Denied)
    }
}

pub(crate) fn store(directory: &Path, provider: &str, value: Option<String>) -> io::Result<()> {
    orbist_trace::skip!("The CLI records completion without credential values");
    let vault = DeviceVault::new(directory);
    let name = format!("oidc.{provider}");
    match value {
        Some(value) => {
            let secret = SecretString::from(value);
            let raw = secret.expose_secret();
            if raw.is_empty() || raw.len() > 4096 || raw.contains(char::is_whitespace) {
                return Err(io::Error::other("Invalid OAuth client secret"));
            }
            vault.store(&name, &secret)
        }
        None => vault.remove(&name),
    }
    .map_err(|_| io::Error::other("Cannot update the device vault"))
}

pub(super) fn open(directory: &Path) -> Option<Box<dyn OidcClient + Send>> {
    orbist_trace::skip!("Registration settings are private to this coordinator");
    let id = |name| std::env::var(name).ok().filter(|id| !id.trim().is_empty());
    configured(
        directory,
        id("ORBIST_GITHUB_CLIENT_ID"),
        id("ORBIST_GOOGLE_CLIENT_ID"),
    )
}

fn configured(
    directory: &Path,
    github: Option<String>,
    google: Option<String>,
) -> Option<Box<dyn OidcClient + Send>> {
    orbist_trace::skip!("Provider construction precedes authenticated cloud requests");
    if github.is_none() && google.is_none() {
        return None;
    }
    let browser = Loopback::bind(Box::new(|url| {
        orbist_engine::execution::open_url(url).map_err(|_| Reason::Unavailable)
    }))
    .ok()?;
    let mut client = HttpOidc::new(
        Box::new(browser),
        Arc::new(Credentials(DeviceVault::new(directory))),
    );
    if let Some(id) = github {
        client = client.with(
            Issuer::GitHub,
            OidcProvider::github(
                &id,
                "oidc.github",
                Box::new(Https::new("https://github.com").ok()?),
                Box::new(Https::new("https://api.github.com").ok()?),
            ),
        );
    }
    if let Some(id) = google {
        client = client.with(
            Issuer::Google,
            OidcProvider::google(
                &id,
                "oidc.google",
                Box::new(Https::new("https://oauth2.googleapis.com").ok()?),
            ),
        );
    }
    Some(Box::new(client))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_registered_clients_are_enabled() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path();
        assert!(configured(path, None, None).is_none());
        let client = configured(path, Some("first".into()), Some("second".into()))
            .ok_or_else(|| io::Error::other("no client"))?;
        assert_eq!(client.audience(Issuer::GitHub).as_deref(), Some("first"));
        assert_eq!(client.audience(Issuer::Google).as_deref(), Some("second"));
        Ok(())
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn credentials_stay_in_the_device_vault() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path();
        let vault = Credentials(DeviceVault::new(path));
        assert!(store(path, "google", Some("bad\nvalue".into())).is_err());
        store(path, "google", Some("test-value".into()))?;
        assert!(
            vault
                .secret("oidc.google")
                .is_ok_and(|v| v.as_str() == "test-value")
        );
        assert!(vault.secret("oidc.github").is_err());
        store(path, "google", None)?;
        assert!(vault.secret("oidc.google").is_err());
        Ok(())
    }
}
