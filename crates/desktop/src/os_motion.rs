use std::process::Command;

fn query() -> Option<(&'static str, &'static [&'static str], &'static str)> {
    if cfg!(target_os = "linux") {
        Some((
            "gsettings",
            &["get", "org.gnome.desktop.interface", "enable-animations"],
            "false",
        ))
    } else if cfg!(target_os = "macos") {
        Some((
            "defaults",
            &["read", "com.apple.universalaccess", "reduceMotion"],
            "1",
        ))
    } else {
        None
    }
}

#[must_use]
pub fn reports_reduced(output: &[u8], reduced: &str) -> bool {
    String::from_utf8_lossy(output).trim() == reduced
}

#[must_use]
pub fn reduced_motion() -> bool {
    query().is_some_and(|(program, arguments, reduced)| {
        Command::new(program)
            .args(arguments)
            .output()
            .is_ok_and(|output| output.status.success() && reports_reduced(&output.stdout, reduced))
    })
}

#[cfg(test)]
mod tests {
    use super::reports_reduced;

    #[test]
    fn reads_the_platform_answer() {
        assert!(reports_reduced(b"false\n", "false"));
        assert!(reports_reduced(b"1\n", "1"));
        assert!(!reports_reduced(b"true\n", "false"));
        assert!(!reports_reduced(b"", "1"));
    }
}
