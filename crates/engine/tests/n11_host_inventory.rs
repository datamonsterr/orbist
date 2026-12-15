#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "support/recorded.rs"]
mod recorded;

use std::collections::BTreeSet;

use orbist_engine::inventory::{
    HostMachine, MachineAdapter, Platform, RawChange, RawPackage, Scope,
    host::{
        Host, Linux, MacOs, Windows, parse_apk, parse_cpuinfo_cores, parse_df_free_mb, parse_dpkg,
        parse_meminfo_mb, parse_profiler_applications, parse_profiler_hardware,
        parse_registry_uninstall, parse_rpm, parse_windows_resources,
    },
};
use recorded::{Recorded, fixture};

fn names(packages: &[RawPackage]) -> Vec<(&str, &str)> {
    packages
        .iter()
        .map(|p| (p.name.as_str(), p.version.as_str()))
        .collect()
}

#[test]
fn linux_package_databases_parse_recorded_output() {
    let dpkg = parse_dpkg(&fixture("linux/dpkg-status"));
    assert_eq!(
        names(&dpkg),
        [
            ("bash", "5.2.37-2+b10"),
            ("coreutils", "9.7-3"),
            ("git", "1:2.47.3-0+deb13u1"),
            ("libc6", "2.41-12+deb13u6"),
        ]
    );
    assert!(dpkg.iter().all(|p| p.manager == "dpkg"));
    let apk = parse_apk(&fixture("linux/apk-installed"));
    assert_eq!(
        names(&apk),
        [("musl", "1.2.5-r9"), ("busybox", "1.37.0-r12")]
    );
    let rpm = parse_rpm(&fixture("linux/rpm-qa"));
    assert_eq!(
        names(&rpm),
        [
            ("openssl", "3.0.13-1.el9"),
            ("bash", "5.1.8-9.el9"),
            ("git", "2.43.5-1.el9")
        ]
    );
}

#[test]
fn linux_resources_parse_proc_and_df() {
    assert_eq!(parse_meminfo_mb(&fixture("linux/meminfo")), Some(15_543));
    assert_eq!(parse_cpuinfo_cores(&fixture("linux/cpuinfo")), 4);
    assert_eq!(parse_df_free_mb(&fixture("linux/df")), Some(197_060));
    assert_eq!(parse_meminfo_mb("MemFree: 1 kB"), None);
    assert_eq!(parse_df_free_mb("Filesystem only"), None);
}

#[test]
fn macos_profiler_output_parses() {
    let apps = parse_profiler_applications(&fixture("macos/applications.json")).unwrap();
    assert_eq!(names(&apps), [("Safari", "17.4.1"), ("Xcode", "15.3")]);
    assert_eq!(
        parse_profiler_hardware(&fixture("macos/hardware.json")).unwrap(),
        (8, 16 * 1024)
    );
    assert!(parse_profiler_applications("{}").is_err());
    assert!(parse_profiler_hardware("not json").is_err());
}

#[test]
fn windows_registry_and_resources_parse() {
    let apps = parse_registry_uninstall(&fixture("windows/uninstall.txt"));
    assert_eq!(
        names(&apps),
        [("Git", "2.44.0"), ("Visual Studio Code", "1.89.1")]
    );
    assert_eq!(
        parse_windows_resources(&fixture("windows/resources.txt")),
        Some((8, 16 * 1024, 102_400))
    );
    assert_eq!(parse_windows_resources("1\r\n"), None);
}

#[test]
fn each_platform_adapter_reads_its_own_sources() {
    let linux = Recorded::linux();
    let mut adapter = Host::new(Linux, &linux);
    assert_eq!(adapter.platform(), Platform::Linux);
    assert_eq!(adapter.read_packages().unwrap().len(), 4);
    let resources = adapter.read_resources().unwrap();
    assert_eq!((resources.os.as_str(), resources.cpu_cores), ("linux", 4));
    assert!(linux.touched("/var/lib/dpkg/status"));
    assert!(!linux.touched("system_profiler"));

    let mac = Recorded::macos();
    let mut adapter = Host::new(MacOs, &mac);
    assert_eq!(adapter.platform(), Platform::MacOs);
    assert_eq!(adapter.read_packages().unwrap().len(), 2);
    let resources = adapter.read_resources().unwrap();
    assert_eq!(
        (
            resources.os.as_str(),
            resources.memory_mb,
            resources.disk_free_mb
        ),
        ("macos", 16_384, 305_164)
    );
    assert!(mac.touched("system_profiler"));
    assert!(!mac.touched("/proc"));

    let windows = Recorded::windows();
    let mut adapter = Host::new(Windows, &windows);
    assert_eq!(adapter.platform(), Platform::Windows);
    assert_eq!(adapter.read_packages().unwrap().len(), 2);
    let resources = adapter.read_resources().unwrap();
    assert_eq!(
        (
            resources.os.as_str(),
            resources.cpu_cores,
            resources.disk_free_mb
        ),
        ("windows", 8, 102_400)
    );
    assert!(windows.touched("reg query"));
}

#[test]
fn missing_package_databases_fail_instead_of_reporting_nothing() {
    let empty = Recorded::default();
    assert!(Host::new(Linux, &empty).read_packages().is_err());
    assert!(Host::new(MacOs, &empty).read_packages().is_err());
    assert!(Host::new(Windows, &empty).read_resources().is_err());
}

#[test]
fn polling_reports_installs_upgrades_and_removals() {
    let source = Recorded::linux();
    let mut adapter = Host::new(Linux, &source);
    let scopes: BTreeSet<_> = [Scope::Packages, Scope::Resources].into_iter().collect();
    assert_eq!(adapter.poll_changes(&scopes).unwrap(), []);
    assert_eq!(adapter.poll_changes(&scopes).unwrap(), []);

    let mut status = fixture("linux/dpkg-status");
    status = status.replace("Version: 9.7-3", "Version: 9.8-1");
    status.push_str("Package: ripgrep\nStatus: install ok installed\nVersion: 14.1.1\n\n");
    let start = status.find("Package: git").unwrap();
    let end = status.find("Package: libc6").unwrap();
    status.replace_range(start..end, "");
    source.replace_file("/var/lib/dpkg/status", status);
    let mut changes = adapter.poll_changes(&scopes).unwrap();
    changes.sort_by_key(|c| format!("{c:?}"));
    assert_eq!(changes.len(), 3);
    assert!(changes.contains(&RawChange::PackageRemoved {
        manager: "dpkg".into(),
        name: "git".into()
    }));
    assert!(changes.iter().any(|c| matches!(
        c,
        RawChange::PackageUpdated(p) if p.name == "coreutils" && p.version == "9.8-1"
    )));
    assert!(changes.iter().any(|c| matches!(
        c,
        RawChange::PackageUpdated(p) if p.name == "ripgrep"
    )));

    source.replace_file("/proc/meminfo", "MemTotal:  8388608 kB\n".into());
    let changes = adapter.poll_changes(&scopes).unwrap();
    assert!(matches!(
        changes.as_slice(),
        [RawChange::ResourcesUpdated(r)] if r.memory_mb == 8192
    ));
}

#[test]
fn polling_outside_the_consented_scopes_reads_nothing_else() {
    let source = Recorded::linux();
    let mut adapter = Host::new(Linux, &source);
    let scopes: BTreeSet<_> = [Scope::Resources].into_iter().collect();
    adapter.poll_changes(&scopes).unwrap();
    assert!(!source.touched("dpkg"));
}

#[test]
fn host_machine_reads_the_home_directory_through_the_native_adapter() {
    let home = tempfile::tempdir().unwrap();
    std::fs::write(
        home.path().join(".gitconfig"),
        "[user]\nname = Ada Lovelace\n",
    )
    .unwrap();
    let mut machine = HostMachine::new(
        home.path().to_path_buf(),
        Box::new(Host::new(Linux, Recorded::linux())),
    );
    let dotfiles = machine.read_dotfiles().unwrap();
    assert!(dotfiles[".gitconfig"].contains("Ada Lovelace"));
    assert_eq!(machine.read_packages().unwrap().len(), 4);
    assert_eq!(machine.read_resources().unwrap().cpu_cores, 4);
}

#[test]
fn system_packages_install_only_valid_names_and_confirm_the_version() {
    use orbist_engine::setup::{HostPackageManager, SystemPackages, TargetOs};

    let source = Recorded::linux();
    let mut packages = SystemPackages::new(&source, TargetOs::Linux);
    assert_eq!(
        packages.installed("git").as_deref(),
        Some("1:2.47.3-0+deb13u1")
    );
    assert_eq!(packages.installed("ripgrep"), None);

    assert!(packages.install("--force", "1").is_err());
    assert!(packages.install("ripgrep", "1 && reboot").is_err());
    assert!(!source.touched("apt-get"));

    let refused = packages.install("ripgrep", "14.1.1").unwrap_err();
    assert!(
        refused.to_string().contains("apt-get") || refused.to_string().contains("not installed")
    );
    assert!(source.touched("run apt-get install -y ripgrep=14.1.1"));

    let mut status = fixture("linux/dpkg-status");
    status.push_str("Package: ripgrep\nStatus: install ok installed\nVersion: 14.1.1\n\n");
    let source = Recorded::linux().command("apt-get", String::new());
    source.replace_file("/var/lib/dpkg/status", status);
    let mut packages = SystemPackages::new(&source, TargetOs::Linux);
    packages.install("ripgrep", "14.1.1").unwrap();
    assert!(packages.install("ripgrep", "13.0.0").is_err());
    assert_eq!(
        packages
            .versions(["ripgrep", "missing"])
            .into_iter()
            .collect::<Vec<_>>(),
        [("ripgrep".to_owned(), "14.1.1".to_owned())]
    );
}

#[test]
fn install_commands_follow_each_platform_package_manager() {
    use orbist_engine::setup::{HostPackageManager, SystemPackages, TargetOs};

    let windows = Recorded::windows().command("winget", String::new());
    let mut packages = SystemPackages::new(&windows, TargetOs::Windows);
    assert!(packages.install("Git", "9.9.9").is_err());
    assert!(windows.touched("run winget install --id Git --exact --version 9.9.9"));

    let mac = Recorded::macos().command("brew", String::new());
    let mut packages = SystemPackages::new(&mac, TargetOs::MacOs);
    assert!(packages.install("ripgrep", "14.1.1").is_err());
    assert!(mac.touched("run brew install ripgrep"));
}

#[test]
fn readiness_compares_installed_versions_not_profile_bytes() {
    use orbist_engine::setup::{
        FsReadinessVerifier, HostPackageManager, ReadinessVerifier, SystemPackages, TargetOs,
    };

    let source = Recorded::linux();
    let packages = SystemPackages::new(&source, TargetOs::Linux);
    let verifier = FsReadinessVerifier {
        versions: packages.versions(["git", "bash", "absent"]),
        project_check: Ok(()),
    };
    assert_eq!(
        verifier.tool_version("git").as_deref(),
        Some("1:2.47.3-0+deb13u1")
    );
    assert_eq!(
        verifier.tool_version("bash").as_deref(),
        Some("5.2.37-2+b10")
    );
    assert_eq!(verifier.tool_version("absent"), None);
    assert_eq!(packages.installed("git"), verifier.tool_version("git"));
}
