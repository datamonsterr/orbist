#[cfg(not(windows))]
fn query() -> Option<(&'static str, &'static [&'static str], &'static str)> {
    orbist_trace::skip!("Select the platform-specific accessibility command");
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
    orbist_trace::skip!("Parse accessibility output without logging command data");
    String::from_utf8_lossy(output).trim() == reduced
}

#[must_use]
pub fn reduced_motion() -> bool {
    let reduced = platform_reduced();
    orbist_trace::event!("desktop.os_motion", "reduced": reduced);
    reduced
}

#[cfg(any(windows, test))]
fn windows_reduced(animations_enabled: Option<bool>) -> bool {
    orbist_trace::skip!("Translate Windows animation preference, defaulting to normal on failure");
    animations_enabled == Some(false)
}

#[cfg(windows)]
fn platform_reduced() -> bool {
    orbist_trace::skip!("The caller records the Windows accessibility result");
    windows_reduced(
        windows::UI::ViewManagement::UISettings::new()
            .and_then(|settings| settings.AnimationsEnabled())
            .ok(),
    )
}

#[cfg(not(windows))]
fn platform_reduced() -> bool {
    orbist_trace::skip!("The caller records the platform accessibility result");
    query().is_some_and(|(program, arguments, reduced)| {
        std::process::Command::new(program)
            .args(arguments)
            .output()
            .is_ok_and(|output| output.status.success() && reports_reduced(&output.stdout, reduced))
    })
}

#[cfg(test)]
mod tests {
    use super::{reports_reduced, windows_reduced};

    #[test]
    fn windows_reduces_only_when_animations_are_disabled() {
        orbist_trace::skip!("Exercise Windows preference mapping without OS access");
        assert!(windows_reduced(Some(false)));
        assert!(!windows_reduced(Some(true)));
        assert!(!windows_reduced(None));
    }

    #[test]
    fn reads_the_platform_answer() {
        orbist_trace::skip!("Exercise Linux and macOS response parsing");
        assert!(reports_reduced(b"false\n", "false"));
        assert!(reports_reduced(b"1\n", "1"));
        assert!(!reports_reduced(b"true\n", "false"));
        assert!(!reports_reduced(b"", "1"));
    }
}
