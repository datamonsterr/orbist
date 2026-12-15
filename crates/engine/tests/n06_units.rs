use orbist_engine::execution::{Platform, service_unit};

fn arguments() -> Vec<String> {
    ["coordinator", "--state", "/home/u/My <State> & \"logs\""]
        .map(str::to_owned)
        .to_vec()
}

#[test]
fn restart_the_linux_service_as_the_owning_user() {
    let unit = service_unit(Platform::Linux, "/opt/orbist/headless", &arguments());
    for line in [
        "ExecStart=\"/opt/orbist/headless\" \"coordinator\" \"--state\" \"/home/u/My <State> & \\\"logs\\\"\"",
        "Restart=always",
        "NoNewPrivileges=true",
        "WantedBy=default.target",
    ] {
        assert!(unit.contents.contains(line), "{line}");
    }
    assert!(!unit.contents.contains("User=root"));
}

#[test]
fn keep_the_macos_agent_alive_at_login() {
    let unit = service_unit(Platform::MacOs, "/opt/orbist/headless", &arguments());
    assert!(unit.contents.contains("<key>RunAtLoad</key><true/>"));
    assert!(unit.contents.contains("<key>KeepAlive</key><true/>"));
    assert!(
        unit.contents
            .contains("My &lt;State&gt; &amp; &quot;logs&quot;")
    );
}

#[test]
fn start_one_unelevated_windows_task_at_logon() {
    let unit = service_unit(Platform::Windows, "C:\\Orbist\\headless.exe", &arguments());
    assert!(unit.contents.contains("<LogonTrigger>"));
    assert!(
        unit.contents
            .contains("<RunLevel>LeastPrivilege</RunLevel>")
    );
    assert!(
        unit.contents
            .contains("<MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>")
    );
    assert!(unit.contents.contains("<RestartOnFailure>"));
}
