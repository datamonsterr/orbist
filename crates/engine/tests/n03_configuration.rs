#![allow(clippy::unwrap_used, clippy::panic)]

use std::{
    fs,
    io::{self, Read},
};

use orbist_engine::execution::{Dependency, ProvisionError, provision, provisioned};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

const TOOL: &[u8] = b"#!/bin/sh\necho ready\n";

struct Interrupted<'a>(&'a [u8]);

impl Read for Interrupted<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.0.is_empty() {
            return Err(io::Error::from(io::ErrorKind::ConnectionReset));
        }
        self.0.read(buffer)
    }
}

fn formatter(name: &str) -> Dependency<'_> {
    Dependency {
        name,
        version: "1.2.0",
        sha256: Sha256::digest(TOOL).into(),
    }
}

fn entries(path: &std::path::Path) -> usize {
    fs::read_dir(path).map_or(0, Iterator::count)
}

#[test]
fn provision_workspace_tool() {
    let workspace = TempDir::new().unwrap();
    let dependency = formatter("fmt");
    assert_eq!(provisioned(workspace.path(), &dependency).unwrap(), None);

    let installed = provision(workspace.path(), &dependency, &mut &*TOOL).unwrap();

    assert!(
        installed.starts_with(
            workspace
                .path()
                .canonicalize()
                .unwrap()
                .join(".orbist/tools")
        )
    );
    assert_eq!(fs::read(&installed).unwrap(), TOOL);
    assert_eq!(
        provisioned(workspace.path(), &dependency).unwrap(),
        Some(installed.clone())
    );
    assert_eq!(entries(&workspace.path().join(".orbist/staging")), 0);
    assert_eq!(
        provision(workspace.path(), &dependency, &mut Interrupted(b"")).unwrap(),
        installed
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        let mode = fs::metadata(&installed).unwrap().permissions().mode();
        assert_eq!(mode & 0o111, 0o100);
    }

    for name in ["../escape", "/etc/passwd", "a/b", "..", ""] {
        assert!(matches!(
            provision(workspace.path(), &formatter(name), &mut &*TOOL),
            Err(ProvisionError::Name)
        ));
    }

    #[cfg(unix)]
    {
        let elsewhere = TempDir::new().unwrap();
        let linked = TempDir::new().unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), linked.path().join(".orbist")).unwrap();
        assert!(matches!(
            provision(linked.path(), &dependency, &mut &*TOOL),
            Err(ProvisionError::Outside)
        ));
        assert_eq!(entries(elsewhere.path()), 0);
    }
}

#[test]
fn recover_failed_install() {
    let workspace = TempDir::new().unwrap();
    let dependency = formatter("fmt");
    let staging = workspace.path().join(".orbist/staging");

    assert!(matches!(
        provision(workspace.path(), &dependency, &mut Interrupted(&TOOL[..4])),
        Err(ProvisionError::Io(_))
    ));
    assert!(matches!(
        provision(workspace.path(), &dependency, &mut &TOOL[..4]),
        Err(ProvisionError::Digest)
    ));
    assert_eq!(provisioned(workspace.path(), &dependency).unwrap(), None);
    assert_eq!(entries(&staging), 0);

    fs::write(staging.join("abandoned"), &TOOL[..4]).unwrap();
    assert_eq!(provisioned(workspace.path(), &dependency).unwrap(), None);
    let installed = provision(workspace.path(), &dependency, &mut &*TOOL).unwrap();

    fs::write(&installed, &TOOL[..4]).unwrap();
    assert_eq!(provisioned(workspace.path(), &dependency).unwrap(), None);
    let repaired = provision(workspace.path(), &dependency, &mut &*TOOL).unwrap();
    assert_eq!(fs::read(repaired).unwrap(), TOOL);
}
