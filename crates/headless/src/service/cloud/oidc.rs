use orbist_cloud::{HttpOidc, Https, Issuer, Loopback, OidcClient, OidcProvider, Reason, Secrets};
use orbist_engine::execution::{DeviceVault, Vault};
use secrecy::{ExposeSecret, SecretString};
use std::{io, path::Path, sync::Arc};
use zeroize::Zeroizing;

struct Credentials {
    vault: DeviceVault,
    builtin: Vec<(&'static str, &'static str)>,
}

impl Secrets for Credentials {
    fn secret(&self, name: &str) -> Result<Zeroizing<String>, Reason> {
        orbist_trace::skip!("Reads an OAuth secret without recording it");
        if let Some((_, secret)) = self.builtin.iter().find(|(known, _)| *known == name) {
            return Ok(Zeroizing::new((*secret).to_owned()));
        }
        self.vault
            .load(name)
            .map_err(|_| Reason::Denied)?
            .filter(|secret| !secret.expose_secret().trim().is_empty())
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

/// A provider registration. `secret` is set only for the built-in pair;
/// a runtime override leaves it unset so the secret comes from the device vault.
#[derive(PartialEq, Eq)]
struct Registration {
    id: String,
    secret: Option<&'static str>,
}

fn present(value: Option<&str>) -> Option<&str> {
    orbist_trace::skip!("Normalize private registration inputs");
    value.map(str::trim).filter(|value| !value.is_empty())
}

/// A runtime id overrides the built-ins and uses only the vault secret.
/// Without one, both built-in halves are required and the vault is not used.
fn registration(
    id: Option<&'static str>,
    secret: Option<&'static str>,
    runtime: Option<&str>,
) -> Option<Registration> {
    orbist_trace::skip!("Pure registration choice; callers record outcomes without values");
    if let Some(id) = present(runtime) {
        return Some(Registration {
            id: id.to_owned(),
            secret: None,
        });
    }
    let (id, secret) = (present(id)?, present(secret)?);
    Some(Registration {
        id: id.to_owned(),
        secret: Some(secret),
    })
}

pub(super) fn open(directory: &Path) -> Option<Box<dyn OidcClient + Send>> {
    orbist_trace::skip!("Registration settings are private to this coordinator");
    let env = |name| std::env::var(name).ok();
    configured(
        directory,
        registration(
            option_env!("ORBIST_GITHUB_CLIENT_ID"),
            option_env!("ORBIST_GITHUB_CLIENT_SECRET"),
            env("ORBIST_GITHUB_CLIENT_ID").as_deref(),
        ),
        registration(
            option_env!("ORBIST_GOOGLE_CLIENT_ID"),
            option_env!("ORBIST_GOOGLE_CLIENT_SECRET"),
            env("ORBIST_GOOGLE_CLIENT_ID").as_deref(),
        ),
    )
}

fn configured(
    directory: &Path,
    github: Option<Registration>,
    google: Option<Registration>,
) -> Option<Box<dyn OidcClient + Send>> {
    orbist_trace::skip!("Provider construction precedes authenticated cloud requests");
    if github.is_none() && google.is_none() {
        return None;
    }
    let builtin = [("oidc.github", &github), ("oidc.google", &google)]
        .into_iter()
        .filter_map(|(name, found)| found.as_ref()?.secret.map(|secret| (name, secret)))
        .collect();
    let browser = Loopback::bind(Box::new(|url| {
        orbist_engine::execution::open_url(url).map_err(|_| Reason::Unavailable)
    }))
    .ok()?;
    let mut client = HttpOidc::new(
        Box::new(browser),
        Arc::new(Credentials {
            vault: DeviceVault::new(directory),
            builtin,
        }),
    );
    if let Some(Registration { id, .. }) = github {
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
    if let Some(Registration { id, .. }) = google {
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

    fn runtime(id: &str) -> Option<Registration> {
        Some(Registration {
            id: id.into(),
            secret: None,
        })
    }

    #[test]
    fn built_in_pair_needs_both_halves() {
        let both = registration(Some(" id "), Some(" s "), None);
        assert!(both.is_some_and(|r| r.id == "id" && r.secret == Some("s")));
        assert!(registration(Some("id"), None, None).is_none());
        assert!(registration(None, Some("s"), None).is_none());
        assert!(registration(None, None, None).is_none());
        assert!(registration(Some("  "), Some("s"), None).is_none());
        assert!(registration(Some("id"), Some("\t\n"), None).is_none());
    }

    #[test]
    fn runtime_id_overrides_without_built_in_secret() {
        assert!(registration(Some("id"), Some("s"), Some(" mine ")) == runtime("mine"));
        assert!(registration(None, None, Some("mine")) == runtime("mine"));
        assert!(registration(Some("id"), None, Some("mine")) == runtime("mine"));
        let blank = registration(Some("id"), Some("s"), Some("  "));
        assert!(blank.is_some_and(|r| r.id == "id" && r.secret == Some("s")));
        assert!(registration(None, None, Some(" ")).is_none());
    }

    #[test]
    fn only_registered_clients_are_enabled() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path();
        assert!(configured(path, None, None).is_none());
        let client = configured(path, runtime("first"), None)
            .ok_or_else(|| io::Error::other("no client"))?;
        assert_eq!(client.audience(Issuer::GitHub).as_deref(), Some("first"));
        assert!(!client.available(Issuer::GitHub));
        assert!(matches!(
            client.authenticate(Issuer::GitHub, &[0; 32]),
            Err(Reason::Denied)
        ));
        assert!(!client.available(Issuer::Google));
        let nonce = [0; 32];
        assert!(matches!(
            client.authenticate(Issuer::Google, &nonce),
            Err(Reason::Unsupported)
        ));
        Ok(())
    }

    #[test]
    fn built_in_secret_wins_only_for_built_in_pairs() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path();
        let client = configured(path, registration(Some("id"), Some("built"), None), None)
            .ok_or_else(|| io::Error::other("no client"))?;
        assert!(client.available(Issuer::GitHub));
        let credentials = Credentials {
            vault: DeviceVault::new(path),
            builtin: vec![("oidc.github", "built")],
        };
        assert!(
            credentials
                .secret("oidc.github")
                .is_ok_and(|v| v.as_str() == "built")
        );
        assert!(credentials.secret("oidc.google").is_err());
        Ok(())
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn credentials_stay_in_the_device_vault() -> io::Result<()> {
        let folder = tempfile::tempdir()?;
        let path = folder.path();
        let vault = Credentials {
            vault: DeviceVault::new(path),
            builtin: Vec::new(),
        };
        let client = configured(
            path,
            None,
            registration(Some("id"), Some("built"), Some("override")),
        )
        .ok_or_else(|| io::Error::other("no client"))?;
        assert!(!client.available(Issuer::Google));
        assert!(store(path, "google", Some("bad\nvalue".into())).is_err());
        store(path, "google", Some("test-value".into()))?;
        assert!(client.available(Issuer::Google));
        assert!(
            vault
                .secret("oidc.google")
                .is_ok_and(|v| v.as_str() == "test-value")
        );
        assert!(vault.secret("oidc.github").is_err());
        store(path, "google", None)?;
        assert!(!client.available(Issuer::Google));
        assert!(vault.secret("oidc.google").is_err());
        Ok(())
    }
}
