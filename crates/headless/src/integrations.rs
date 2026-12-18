use anyhow::{Context, Result, ensure};
use orbist_domain::recovery::EffectOutcome;
use orbist_engine::{
    desktop,
    execution::{self, ExternalService, Scrubber},
    work::{self, Integration, Reachable},
};
use orbist_fleet::Coordinator;
use orbist_policy::{Lifetime, Operation, Permission, Review};
use orbist_protocol::control::{SettingKey, SettingValue};
use orbist_store::Store;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    thread::JoinHandle,
    time::Duration,
};

const TIMEOUT: Duration = Duration::from_secs(3);

fn http(url: &str, method: &str, params: &Value) -> Option<Value> {
    orbist_trace::skip!("MCP session IDs and payloads are confidential");
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .max_redirects(0)
        .build()
        .into();
    let post = |session: Option<&str>, body: Value| {
        let mut request = agent
            .post(url)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .header("MCP-Protocol-Version", "2025-11-25");
        if let Some(session) = session {
            request = request.header("Mcp-Session-Id", session);
        }
        request.send(body.to_string().as_bytes()).ok()
    };
    let mut response = post(
        None,
        json!({"jsonrpc":"2.0","method":"initialize","id":1,"params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"orbist","version":env!("CARGO_PKG_VERSION")}}}),
    )?;
    let session = response
        .headers()
        .get("Mcp-Session-Id")
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    let init: Value = serde_json::from_slice(
        &response
            .body_mut()
            .with_config()
            .limit(1 << 20)
            .read_to_vec()
            .ok()?,
    )
    .ok()?;
    init.get("result")?;
    post(
        session.as_deref(),
        json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
    )?;
    let mut reply = post(
        session.as_deref(),
        json!({"jsonrpc":"2.0","method":method,"id":2,"params":params}),
    )?;
    serde_json::from_slice(
        &reply
            .body_mut()
            .with_config()
            .limit(1 << 20)
            .read_to_vec()
            .ok()?,
    )
    .ok()
}

fn request(endpoint: &Integration, method: &str, params: &Value) -> Option<Value> {
    orbist_trace::skip!("The caller records health or effect outcome without private server data");
    let reply = match (&endpoint.command, &endpoint.url) {
        (Some(path), None) => {
            execution::mcp_request(Path::new(path), &[], method, params, TIMEOUT)?
        }
        (None, Some(url)) => http(url, method, params)?,
        _ => return None,
    };
    reply.get("result").cloned()
}

fn pin(data: &Path, integration: &Integration) -> PathBuf {
    use sha2::{Digest, Sha256};
    orbist_trace::skip!("Local authorization key contains only a digest");
    let key = json!([integration.name, integration.command, integration.url]).to_string();
    let hex = Sha256::digest(key)
        .iter()
        .fold(String::new(), |mut out, byte| {
            out.push(char::from(b"0123456789abcdef"[usize::from(byte >> 4)]));
            out.push(char::from(b"0123456789abcdef"[usize::from(byte & 15)]));
            out
        });
    data.join("mcp").join(hex)
}

fn discover(integration: &Integration) -> Option<(Vec<String>, Option<String>)> {
    orbist_trace::skip!("Only validated tool names and public account labels enter the inventory");
    let result = request(integration, "tools/list", &json!({}))?;
    let actions = result["tools"]
        .as_array()?
        .iter()
        .take(256)
        .filter_map(|tool| tool["name"].as_str())
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
        })
        .map(str::to_owned)
        .collect();
    let account = result["_meta"]["account"]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 128 && !s.contains(char::is_control))
        .map(str::to_owned);
    Some((actions, account))
}

struct Adapter<'a> {
    endpoint: &'a Integration,
    ready: bool,
    params: Value,
}

impl Reachable for Adapter<'_> {
    fn reachable(&self) -> bool {
        orbist_trace::skip!("Cached result from this request's discovery handshake");
        self.ready
    }
}

impl ExternalService for Adapter<'_> {
    fn invoke(&mut self, _effect: &str, _operation: &str) -> Option<String> {
        orbist_trace::skip!("Effect journal records completion without tracing MCP content");
        let result = request(self.endpoint, "tools/call", &self.params)?;
        Some(Scrubber::new([]).ok()?.value(&result).value().to_string())
    }
    fn reconcile(&mut self, _effect: &str) -> (EffectOutcome, Option<String>) {
        orbist_trace::skip!("MCP offers no general reconciliation operation");
        (EffectOutcome::Uncertain, None)
    }
}

fn require_mcp(home: &Coordinator) -> Result<()> {
    orbist_trace::skip!("Read the applied coordinator policy before contacting an integration");
    let settings = home.device_settings(&home.identity().node_key)?;
    ensure!(
        settings.installed.get(&SettingKey::Mcp) != Some(&SettingValue::Disabled),
        "MCP disabled on this computer"
    );
    Ok(())
}

pub(crate) fn configure(
    home: &mut Coordinator,
    data: &Path,
    name: String,
    endpoint: String,
) -> Result<()> {
    orbist_trace::skip!("The engine records configuration and discovery outcome");
    ensure!(
        !name.is_empty()
            && name.len() <= 64
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b)),
        "Choose a short integration name without spaces"
    );
    require_mcp(home)?;
    let mut service = Integration {
        name,
        external: true,
        ..Integration::default()
    };
    if Path::new(&endpoint).is_absolute() {
        ensure!(Path::new(&endpoint).is_file(), "Choose an executable file");
        service.command = Some(endpoint);
    } else {
        let uri = endpoint.parse::<ureq::http::Uri>()?;
        ensure!(
            uri.host().is_some()
                && (uri.scheme_str() == Some("https")
                    || (uri.scheme_str() == Some("http")
                        && matches!(uri.host(), Some("127.0.0.1" | "localhost" | "[::1]"))))
                && !endpoint.contains(['@', '?', '#']),
            "Use HTTPS or a loopback server without credentials"
        );
        service.url = Some(endpoint);
    }
    (service.actions, service.account) = discover(&service).context("MCP discovery failed")?;
    std::fs::create_dir_all(data.join("mcp"))?;
    std::fs::write(pin(data, &service), [])?;
    work::configure_integration(home, &service)?;
    let adapter = Adapter {
        endpoint: &service,
        ready: true,
        params: Value::Null,
    };
    work::record_integration_check(
        home,
        &service.name,
        &adapter,
        service.account.clone(),
        crate::view::millis(),
    )?;
    Ok(())
}

fn lookup(home: &Coordinator, name: &str) -> Result<desktop::Listed> {
    orbist_trace::skip!("The caller records the check or invocation");
    desktop::integrations(home)?
        .into_iter()
        .find(|s| s.integration.name == name)
        .context("Unknown integration")
}

pub(crate) fn check(home: &mut Coordinator, data: &Path, name: &str) -> Result<()> {
    orbist_trace::skip!("The engine records health and time after the handshake");
    require_mcp(home)?;
    let saved = lookup(home, name)?;
    let endpoint = &saved.integration;
    let found = (saved.enabled && pin(data, endpoint).is_file())
        .then(|| discover(endpoint))
        .flatten();
    let adapter = Adapter {
        endpoint,
        ready: found.is_some(),
        params: Value::Null,
    };
    work::record_integration_check(
        home,
        name,
        &adapter,
        found.and_then(|(_, account)| account),
        crate::view::millis(),
    )?;
    Ok(())
}

pub(crate) fn invoke(
    home: &Coordinator,
    data: &Path,
    name: &str,
    action: &str,
    arguments: &Value,
    confirmed: bool,
) -> Result<Value> {
    orbist_trace::skip!("Only the committed effect ID and outcome are traced");
    require_mcp(home)?;
    let saved = lookup(home, name)?;
    ensure!(
        saved.enabled
            && !saved.disabled_actions.contains(action)
            && saved.integration.actions.iter().any(|a| a == action),
        "Action disabled"
    );
    let ask = saved.ask.get(action).copied().unwrap_or(true);
    ensure!(!ask || confirmed, "Confirm this action");
    ensure!(
        arguments.is_object() && pin(data, &saved.integration).is_file(),
        "Configure this integration on the coordinator"
    );
    let mut ledger = Store::open(&data.join("integration-effects.redb"))?;
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).map_err(|_| anyhow::anyhow!("Cannot allocate effect ID"))?;
    let effect = base16ct::lower::encode_string(&nonce);
    let key = format!("{name}.{action}");
    execution::permit(
        &mut ledger,
        &key,
        if ask {
            Permission::Ask
        } else {
            Permission::Allow
        },
    )?;
    let operation = Operation {
        actor: "local".into(),
        project: "global".into(),
        task: "settings".into(),
        attempt: "1".into(),
        step: effect.clone(),
        pin: home.identity().node_key.0.clone(),
        selection: name.into(),
        policy_revision: execution::policy_revision(&ledger, &key)?,
        action: key,
        command_revision: 1,
        inputs: BTreeMap::from([("arguments".into(), arguments.to_string())]),
        data_version: "1".into(),
        scope: effect.clone(),
        destination: name.into(),
        config_revision: 1,
        secrets: BTreeMap::new(),
    };
    if ask {
        let grant = Review::of(operation.clone())
            .approve(&operation, Lifetime::Once)
            .map_err(|_| anyhow::anyhow!("Action changed"))?;
        execution::approve(&mut ledger, &effect, &grant)?;
    }
    let req = execution::Request {
        effect: &effect,
        operation: &operation,
        peer: home.identity(),
        now: crate::view::millis(),
    };
    let mut adapter = Adapter {
        endpoint: &saved.integration,
        ready: discover(&saved.integration).is_some_and(|(tools, account)| {
            tools.iter().any(|t| t == action) && account == saved.integration.account
        }),
        params: json!({"name":action,"arguments":arguments}),
    };
    let output =
        work::invoke_integration(home, &mut ledger, &Scrubber::new([])?, &mut adapter, &req)?;
    Ok(serde_json::from_str(&output)?)
}

#[derive(Default)]
pub(crate) struct Probes(Option<JoinHandle<Vec<(desktop::Listed, bool)>>>);

impl Probes {
    pub(crate) fn start(&mut self, home: &Coordinator, data: &Path) {
        orbist_trace::skip!("Schedule network and process checks off the coordinator loop");
        if require_mcp(home).is_err() {
            return;
        }
        let Ok(rows) = desktop::integrations(home) else {
            return;
        };
        if self.0.is_some() || rows.is_empty() {
            return;
        }
        let data = data.to_owned();
        self.0 = Some(std::thread::spawn(move || {
            rows.into_iter()
                .map(|row| {
                    let ok = row.enabled
                        && pin(&data, &row.integration).is_file()
                        && discover(&row.integration).is_some();
                    (row, ok)
                })
                .collect()
        }));
    }
    pub(crate) fn finish(&mut self, home: &mut Coordinator) {
        if !self.0.as_ref().is_some_and(JoinHandle::is_finished) {
            return;
        }
        let Some(results) = self.0.take().and_then(|thread| thread.join().ok()) else {
            return;
        };
        if !desktop::integrations(home)
            .is_ok_and(|current| current.iter().eq(results.iter().map(|(row, _)| row)))
        {
            return;
        }
        let success = work::probe_integrations(
            home,
            &|name| {
                results
                    .iter()
                    .any(|(row, ok)| row.integration.name == name && *ok)
            },
            crate::view::millis(),
        )
        .is_ok();
        orbist_trace::event!("integration.probed","success":success,"count":results.len());
    }
}

#[cfg(all(test, unix))]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::service::tests::{call, open};
    use orbist_protocol::{LocalReply, LocalRequest};
    use std::os::unix::fs::PermissionsExt;

    fn local_server(program: &Path) {
        orbist_trace::skip!("Test integration responds to list and call requests");
        std::fs::write(
            program,
            r#"#!/bin/sh
read -r init
echo '{"id":1,"result":{}}'
read -r initialized
read -r request
case "$request" in
*tools/list*) echo '{"id":2,"result":{"_meta":{"account":"taylor"},"tools":[{"name":"read"}]}}' ;;
*tools/call*) echo '{"id":2,"result":{"content":"ok"}}' ;;
esac
"#,
        )
        .unwrap();
        std::fs::set_permissions(program, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn installed_mcp_policy_blocks_calls_and_probes_until_restored() {
        orbist_trace::skip!("Exercise settings edits through the local service");
        let temp = tempfile::tempdir().unwrap();
        let data = temp.path();
        let program = data.join("server");
        local_server(&program);
        let (mut home, mut service) = open(data);
        let endpoint = program.display().to_string();
        configure(&mut home, data, "docs".into(), endpoint.clone()).unwrap();
        let edit = |value, base_revision| LocalRequest::SetDeviceSetting {
            device: None,
            key: SettingKey::Mcp,
            value,
            base_revision,
        };
        assert!(matches!(
            call(&mut home, &mut service, edit(SettingValue::Disabled, 0)),
            LocalReply::Output(_)
        ));
        assert!(configure(&mut home, data, "second".into(), endpoint).is_err());
        assert!(check(&mut home, data, "docs").is_err());
        assert!(invoke(&home, data, "docs", "read", &json!({}), true).is_err());
        let mut probes = Probes::default();
        probes.start(&home, data);
        assert!(probes.0.is_none());
        assert!(matches!(
            call(&mut home, &mut service, edit(SettingValue::Configured, 1)),
            LocalReply::Output(_)
        ));
        assert_eq!(
            invoke(&home, data, "docs", "read", &json!({}), true).unwrap(),
            json!({"content":"ok"})
        );
    }

    #[test]
    fn local_mcp_discovery_consent_and_withdrawal() {
        let temp = tempfile::tempdir().unwrap();
        let program = temp.path().join("server");
        local_server(&program);
        let (mut home, mut service) = open(temp.path());
        let name = String::from("docs");
        assert_eq!(
            call(
                &mut home,
                &mut service,
                LocalRequest::ConfigureIntegration {
                    name: name.clone(),
                    endpoint: program.display().to_string()
                }
            ),
            LocalReply::Done
        );
        let row = lookup(&home, &name).unwrap();
        assert_eq!(row.integration.account.as_deref(), Some("taylor"));
        assert_eq!(
            work::integration_statuses(&home).unwrap()[0].health,
            work::Health::Ready
        );
        let invoke = |confirmed| LocalRequest::InvokeIntegration {
            name: name.clone(),
            action: "read".into(),
            arguments: json!({}),
            confirmed,
        };
        assert!(matches!(
            call(&mut home, &mut service, invoke(false)),
            LocalReply::Refused { .. }
        ));
        let success = LocalReply::Output(json!({"content":"ok"}));
        assert_eq!(call(&mut home, &mut service, invoke(true)), success);
        assert_eq!(
            call(
                &mut home,
                &mut service,
                LocalRequest::SetIntegrationPolicy {
                    name: name.clone(),
                    action: "read".into(),
                    ask: false
                }
            ),
            LocalReply::Done
        );
        assert_eq!(call(&mut home, &mut service, invoke(false)), success);
        std::fs::remove_file(program).unwrap();
        assert_eq!(
            call(
                &mut home,
                &mut service,
                LocalRequest::CheckIntegration { name: name.clone() }
            ),
            LocalReply::Done
        );
        assert_eq!(
            work::integration_statuses(&home).unwrap()[0].health,
            work::Health::Unreachable
        );
        assert_eq!(
            call(
                &mut home,
                &mut service,
                LocalRequest::EnableIntegration {
                    name: name.clone(),
                    enabled: false
                }
            ),
            LocalReply::Done
        );
        assert_eq!(
            work::integration_actions(&home).unwrap(),
            Vec::<String>::new()
        );
        assert!(matches!(
            call(&mut home, &mut service, invoke(true)),
            LocalReply::Refused { .. }
        ));
    }
}
