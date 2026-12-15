use orbist_cloud::*;
use std::{env, path::PathBuf};

type Test = Result<(), Box<dyn std::error::Error>>;

fn secrets() -> Option<DirSecrets> {
    env::var_os("ORBIST_LIVE_CLOUD").map(|dir| DirSecrets::new(PathBuf::from(dir)))
}

#[test]
fn live_cloudflare_lists_databases() -> Test {
    let Some(vault) = secrets() else {
        return Ok(());
    };
    let account = vault.secret("cloudflare-account")?;
    let token = vault.secret("cloudflare-token")?;
    let https = Https::new("https://api.cloudflare.com/client/v4")?;
    let response = https.send(
        &Req::new("GET", format!("/accounts/{}/d1/database", account.as_str()))
            .header("authorization", format!("Bearer {}", token.as_str())),
    )?;
    assert_eq!(response.status, 200);
    Ok(())
}

#[cfg(unix)]
#[test]
fn live_docker_answers_ping() -> Test {
    let Some(socket) = env::var_os("ORBIST_LIVE_DOCKER_SOCKET") else {
        return Ok(());
    };
    let response = UnixSocket(PathBuf::from(socket)).send(&Req::new("GET", "/_ping"))?;
    assert_eq!(response.status, 200);
    assert_eq!(response.body, b"OK");
    Ok(())
}

#[test]
fn live_google_publishes_its_issuer() -> Test {
    if secrets().is_none() {
        return Ok(());
    }
    let https = Https::new("https://accounts.google.com")?;
    let response = https.send(&Req::new("GET", "/.well-known/openid-configuration"))?;
    assert_eq!(response.status, 200);
    let document: serde_json::Value = response.json()?;
    assert_eq!(document["issuer"], "https://accounts.google.com");
    assert_eq!(
        document["authorization_endpoint"],
        "https://accounts.google.com/o/oauth2/v2/auth"
    );
    Ok(())
}
