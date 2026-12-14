#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Linux,
    MacOs,
    Windows,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    pub file: &'static str,
    pub contents: String,
    pub enable: &'static str,
}

fn quoted(argument: &str) -> String {
    format!(
        "\"{}\"",
        argument.replace('\\', "\\\\").replace('"', "\\\"")
    )
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[must_use]
pub fn service_unit(platform: Platform, program: &str, arguments: &[String]) -> Unit {
    match platform {
        Platform::Linux => systemd(program, arguments),
        Platform::MacOs => launchd(program, arguments),
        Platform::Windows => task_scheduler(program, arguments),
    }
}

fn systemd(program: &str, arguments: &[String]) -> Unit {
    let command: Vec<String> = std::iter::once(program)
        .chain(arguments.iter().map(String::as_str))
        .map(quoted)
        .collect();
    Unit {
        file: "orbist.service",
        contents: format!(
            "[Unit]\nDescription=Orbist service\n\n[Service]\nExecStart={}\nRestart=always\nRestartSec=2\nNoNewPrivileges=true\n\n[Install]\nWantedBy=default.target\n",
            command.join(" ")
        ),
        enable: "systemctl --user enable --now orbist.service && loginctl enable-linger",
    }
}

fn launchd(program: &str, arguments: &[String]) -> Unit {
    let command = std::iter::once(program)
        .chain(arguments.iter().map(String::as_str))
        .map(escaped)
        .collect::<Vec<_>>()
        .join("</string><string>");
    Unit {
        file: "dev.orbist.service.plist",
        contents: format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>Label</key><string>dev.orbist.service</string><key>ProgramArguments</key><array><string>{command}</string></array><key>RunAtLoad</key><true/><key>KeepAlive</key><true/></dict></plist>\n"
        ),
        enable: "launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/dev.orbist.service.plist",
    }
}

fn task_scheduler(program: &str, arguments: &[String]) -> Unit {
    let command: Vec<String> = arguments.iter().map(|argument| quoted(argument)).collect();
    Unit {
        file: "orbist-task.xml",
        contents: format!(
            "<?xml version=\"1.0\"?>\n<Task version=\"1.3\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\"><Triggers><LogonTrigger><Enabled>true</Enabled></LogonTrigger></Triggers><Principals><Principal><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals><Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><ExecutionTimeLimit>PT0S</ExecutionTimeLimit><RestartOnFailure><Interval>PT1M</Interval><Count>999</Count></RestartOnFailure></Settings><Actions><Exec><Command>{}</Command><Arguments>{}</Arguments></Exec></Actions></Task>\n",
            escaped(program),
            escaped(&command.join(" "))
        ),
        enable: "schtasks /create /tn Orbist /xml orbist-task.xml",
    }
}
