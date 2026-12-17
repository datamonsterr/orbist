#![allow(
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::map_unwrap_or
)]
mod support;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use orbist_cloud::*;
use serde_json::json;
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    sync::{Arc, Mutex},
};
use support::{Seen, http, json as reply};

type Test = Result<(), Box<dyn std::error::Error>>;

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 3 <= bytes.len() {
            out.push(u8::from_str_radix(&text[i + 1..i + 3], 16).unwrap_or(b'?'));
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query(url: &str) -> BTreeMap<String, String> {
    url.split_once('?')
        .map(|(_, q)| q)
        .unwrap_or_default()
        .split('&')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (k.to_owned(), percent_decode(v)))
        .collect()
}

#[derive(Clone, Default)]
struct Browser {
    urls: Arc<Mutex<Vec<String>>>,
    tamper: bool,
}
impl Authorizer for Browser {
    fn redirect_uri(&self) -> String {
        "http://127.0.0.1:4455/callback".into()
    }
    fn authorize(&self, url: &str) -> Result<Callback, Reason> {
        self.urls.lock().expect("urls").push(url.to_owned());
        let state = query(url).remove("state").unwrap_or_default();
        Ok(Callback {
            code: "code-1".into(),
            state: if self.tamper { "forged".into() } else { state },
        })
    }
}

fn vault() -> Result<Arc<MemorySecrets>, Reason> {
    let vault = MemorySecrets::default();
    vault.set("github-secret", "gh-client-secret")?;
    vault.set("google-secret", "g-client-secret")?;
    Ok(Arc::new(vault))
}

fn challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(digest(verifier.as_bytes()))
}

fn form(seen: &Seen) -> BTreeMap<String, String> {
    seen.text()
        .split('&')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (k.to_owned(), percent_decode(v)))
        .collect()
}

fn token(claims: &serde_json::Value) -> String {
    let part = |value: &serde_json::Value| URL_SAFE_NO_PAD.encode(value.to_string());
    format!("{}.{}.c2ln", part(&json!({"alg": "RS256"})), part(claims))
}

#[test]
fn github_authorization_code_with_pkce() -> Test {
    let browser = Browser::default();
    let (token_server, token_base) = http(Box::new(|_: &Seen| {
        reply(
            200,
            &json!({"access_token": "gho_abc", "token_type": "bearer"}),
        )
    }));
    let (user_server, user_base) = http(Box::new(|_: &Seen| {
        reply(200, &json!({"id": 4242, "login": "ada", "email": null}))
    }));
    let (directory_server, directory_base) = http(Box::new(|_: &Seen| {
        reply(200, &json!({"workspaces": [5, 6]}))
    }));
    let client = HttpOidc::new(Box::new(browser.clone()), vault()?)
        .with(
            Issuer::GitHub,
            OidcProvider::github(
                "gh-client",
                "github-secret",
                Box::new(Https::new(&token_base)?),
                Box::new(Https::new(&user_base)?),
            ),
        )
        .with_directory(Directory {
            transport: Box::new(Https::new(&directory_base)?),
        })
        .at(|| 1_000);

    let mut profile = Profile::default();
    let audience = client.audience(Issuer::GitHub).expect("audience");
    assert_eq!(audience, "gh-client");
    let view = profile
        .sign_in(SignIn::Provider(Issuer::GitHub), &client, &audience, 1_000)?
        .expect("view");
    assert_eq!(view.subject.subject, "4242");
    assert_eq!(view.display_name, "ada");
    assert_eq!(view.locked, [Id::new(5)?, Id::new(6)?]);

    let url = browser.urls.lock().expect("urls")[0].clone();
    assert!(url.starts_with("https://github.com/login/oauth/authorize?"));
    let params = query(&url);
    assert_eq!(params["response_type"], "code");
    assert_eq!(params["client_id"], "gh-client");
    assert_eq!(params["redirect_uri"], "http://127.0.0.1:4455/callback");
    assert_eq!(params["scope"], "read:user");
    assert_eq!(params["code_challenge_method"], "S256");
    assert_eq!(params["code_challenge"].len(), 43);
    assert!(!params.contains_key("nonce"));
    assert!(url.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A4455%2Fcallback"));

    let exchange = &token_server.requests()[0];
    assert_eq!(exchange.method, "POST");
    assert_eq!(exchange.path, "/login/oauth/access_token");
    assert_eq!(
        exchange.header("content-type"),
        Some("application/x-www-form-urlencoded")
    );
    assert_eq!(exchange.header("accept"), Some("application/json"));
    let body = form(exchange);
    assert_eq!(body["grant_type"], "authorization_code");
    assert_eq!(body["code"], "code-1");
    assert_eq!(body["client_id"], "gh-client");
    assert_eq!(body["client_secret"], "gh-client-secret");
    assert_eq!(body["redirect_uri"], "http://127.0.0.1:4455/callback");
    assert_eq!(challenge(&body["code_verifier"]), params["code_challenge"]);

    let profile_request = &user_server.requests()[0];
    assert_eq!(profile_request.path, "/user");
    assert_eq!(
        profile_request.header("authorization"),
        Some("Bearer gho_abc")
    );
    assert_eq!(profile_request.header("user-agent"), Some("orbist"));

    let listing = &directory_server.requests()[0];
    assert_eq!(listing.path, "/v1/discovery");
    assert_eq!(listing.header("authorization"), Some("Bearer gho_abc"));
    assert_eq!(listing.header("x-orbist-issuer"), Some("github"));
    Ok(())
}

fn google_client(
    browser: &Browser,
    claims: impl Fn(&str) -> serde_json::Value + Send + 'static,
    secrets: Arc<MemorySecrets>,
) -> Result<(HttpOidc, support::Server), Reason> {
    let urls = browser.urls.clone();
    let (server, base) = http(Box::new(move |_: &Seen| {
        let url = urls
            .lock()
            .expect("urls")
            .last()
            .cloned()
            .unwrap_or_default();
        let nonce = query(&url).remove("nonce").unwrap_or_default();
        reply(
            200,
            &json!({"id_token": token(&claims(&nonce)), "access_token": "ya29"}),
        )
    }));
    let client = HttpOidc::new(Box::new(browser.clone()), secrets)
        .with(
            Issuer::Google,
            OidcProvider::google("g-client", "google-secret", Box::new(Https::new(&base)?)),
        )
        .at(|| 1_000);
    Ok((client, server))
}

fn good(nonce: &str) -> serde_json::Value {
    json!({
        "iss": "https://accounts.google.com",
        "aud": "g-client",
        "sub": "1100",
        "email": "ada@example.com",
        "nonce": nonce,
        "exp": 2_000
    })
}

#[test]
fn google_id_token_checks_issuer_audience_nonce_and_expiry() -> Test {
    let browser = Browser::default();
    let (client, server) = google_client(&browser, good, vault()?)?;
    let (_directory, directory) = http(Box::new(|_: &Seen| reply(200, &json!({"workspaces": []}))));
    let client = client.with_directory(Directory {
        transport: Box::new(Https::new(&directory)?),
    });
    let nonce = [7; 32];
    let claims = client.authenticate(Issuer::Google, &nonce)?;
    assert_eq!(
        (
            claims.subject.as_str(),
            claims.audience.as_str(),
            claims.expires
        ),
        ("1100", "g-client", 2_000)
    );
    assert_eq!(claims.nonce, nonce);
    assert_eq!(claims.email, "ada@example.com");
    let url = browser.urls.lock().expect("urls")[0].clone();
    assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"));
    let params = query(&url);
    assert_eq!(params["scope"], "openid email");
    assert_eq!(params["nonce"], URL_SAFE_NO_PAD.encode(nonce));
    assert_eq!(params["code_challenge_method"], "S256");
    assert_eq!(server.requests()[0].path, "/token");
    assert_eq!(
        challenge(&form(&server.requests()[0])["code_verifier"]),
        params["code_challenge"]
    );

    let mut profile = Profile::default();
    assert_eq!(
        profile
            .sign_in(SignIn::Provider(Issuer::Google), &client, "orbist", 1_000)
            .unwrap_err(),
        Reason::Denied
    );
    let view = profile
        .sign_in(SignIn::Provider(Issuer::Google), &client, "g-client", 1_000)?
        .expect("view");
    assert_eq!(view.subject.subject, "1100");
    let (expired, _server) = google_client(
        &browser,
        |n| json!({"iss": "accounts.google.com", "aud": ["g-client"], "sub": "1", "nonce": n, "exp": 999}),
        vault()?,
    )?;
    assert_eq!(
        Profile::default()
            .sign_in(
                SignIn::Provider(Issuer::Google),
                &expired,
                "g-client",
                1_000
            )
            .unwrap_err(),
        Reason::Denied
    );
    Ok(())
}

#[test]
fn forged_or_mismatched_sign_ins_are_denied() -> Test {
    let nonce = [1; 32];
    let forged = |claims: fn(&str) -> serde_json::Value| -> Result<Reason, Reason> {
        let browser = Browser::default();
        let (client, _server) = google_client(&browser, claims, vault()?)?;
        client
            .authenticate(Issuer::Google, &nonce)
            .map(|_| Reason::Invalid)
    };
    assert_eq!(
        forged(
            |_| json!({"iss": "https://accounts.google.com", "aud": "g-client", "sub": "1", "nonce": "replayed", "exp": 5_000})
        ),
        Err(Reason::Denied)
    );
    assert_eq!(
        forged(
            |n| json!({"iss": "https://accounts.google.com", "aud": "someone-else", "sub": "1", "nonce": n, "exp": 5_000})
        ),
        Err(Reason::Denied)
    );
    assert_eq!(
        forged(
            |n| json!({"iss": "https://accounts.google.com", "aud": ["g-client", "other"], "sub": "1", "nonce": n, "exp": 5_000})
        ),
        Err(Reason::Denied)
    );
    assert_eq!(
        forged(
            |n| json!({"iss": "https://evil.example", "aud": "g-client", "sub": "1", "nonce": n, "exp": 5_000})
        ),
        Err(Reason::Denied)
    );

    let browser = Browser {
        tamper: true,
        ..Browser::default()
    };
    let (client, server) = google_client(&browser, good, vault()?)?;
    assert_eq!(
        client.authenticate(Issuer::Google, &nonce).unwrap_err(),
        Reason::Denied
    );
    assert!(server.requests().is_empty());

    let (client, server) = google_client(
        &Browser::default(),
        good,
        Arc::new(MemorySecrets::default()),
    )?;
    assert_eq!(
        client.authenticate(Issuer::Google, &nonce).unwrap_err(),
        Reason::Denied
    );
    assert!(server.requests().is_empty());

    let (_rejecting, base) = http(Box::new(|_: &Seen| (400, b"{}".to_vec())));
    let client = HttpOidc::new(Box::new(Browser::default()), vault()?).with(
        Issuer::Google,
        OidcProvider::google("g-client", "google-secret", Box::new(Https::new(&base)?)),
    );
    assert_eq!(
        client.authenticate(Issuer::Google, &nonce).unwrap_err(),
        Reason::Invalid
    );
    assert_eq!(
        client.authenticate(Issuer::GitHub, &nonce).unwrap_err(),
        Reason::Unsupported
    );
    let (local, _server) = google_client(&Browser::default(), good, vault()?)?;
    let view = Profile::default()
        .sign_in(SignIn::Provider(Issuer::Google), &local, "g-client", 1_000)?
        .expect("verified without directory");
    assert_eq!(view.locked, Vec::<Id>::new());
    Ok(())
}

#[test]
fn discovery_requires_the_authenticated_subject() -> Test {
    let (_directory, base) = http(Box::new(|_: &Seen| reply(200, &json!({"workspaces": [3]}))));
    let browser = Browser::default();
    let (client, _token) = google_client(&browser, good, vault()?)?;
    let client = client.with_directory(Directory {
        transport: Box::new(Https::new(&base)?),
    });
    let stranger = Subject {
        issuer: Issuer::Google,
        subject: "1100".into(),
    };
    assert_eq!(client.discover(&stranger).unwrap_err(), Reason::Denied);
    client.authenticate(Issuer::Google, &[2; 32])?;
    assert_eq!(client.discover(&stranger)?, [Id::new(3)?]);
    assert_eq!(
        client
            .discover(&Subject {
                issuer: Issuer::Google,
                subject: "other".into()
            })
            .unwrap_err(),
        Reason::Denied
    );
    Ok(())
}

fn callback(url: &str, request: String) {
    let target = query(url)["redirect_uri"]
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or_default()
        .to_owned();
    std::thread::spawn(move || {
        let mut stream = std::net::TcpStream::connect(target).expect("connect");
        stream.write_all(request.as_bytes()).expect("write");
        let mut reply = String::new();
        stream.read_to_string(&mut reply).expect("read");
        assert!(reply.starts_with("HTTP/1.1"));
    });
}

#[test]
fn loopback_receives_the_redirect_once() -> Test {
    let seen = Arc::new(Mutex::new(String::new()));
    let log = seen.clone();
    let loopback = Loopback::bind(Box::new(move |url| {
        *log.lock().expect("log") = url.to_owned();
        callback(
            url,
            "GET /callback?code=a%2Bb&state=xyz HTTP/1.1\r\nHost: localhost\r\n\r\n".into(),
        );
        Ok(())
    }))?;
    assert!(loopback.redirect_uri().starts_with("http://127.0.0.1:"));
    assert!(loopback.redirect_uri().ends_with("/callback"));
    let url = format!(
        "https://issuer.example/authorize?redirect_uri={}",
        loopback
            .redirect_uri()
            .replace(':', "%3A")
            .replace('/', "%2F")
    );
    assert_eq!(
        loopback.authorize(&url)?,
        Callback {
            code: "a+b".into(),
            state: "xyz".into()
        }
    );
    assert_eq!(*seen.lock().expect("log"), url);

    let denied = Loopback::bind(Box::new(|url| {
        callback(
            url,
            "GET /callback?error=access_denied&state=xyz HTTP/1.1\r\n\r\n".into(),
        );
        Ok(())
    }))?;
    let url = format!(
        "https://issuer.example/authorize?redirect_uri={}",
        denied
            .redirect_uri()
            .replace(':', "%3A")
            .replace('/', "%2F")
    );
    assert_eq!(denied.authorize(&url).unwrap_err(), Reason::Denied);
    Ok(())
}
