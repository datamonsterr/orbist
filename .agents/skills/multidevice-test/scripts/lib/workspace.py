"""Discover Orbist packages in the target Cargo workspace."""

from pathlib import Path
import tomllib


def workspace_packages(root: Path):
    manifest = root / "Cargo.toml"
    if not manifest.is_file():
        return
    cargo = tomllib.loads(manifest.read_text(encoding="utf-8"))
    if "package" in cargo:
        yield root, cargo
    workspace = cargo.get("workspace", {})
    excluded = {
        path for pattern in workspace.get("exclude", [])
        for path in root.glob(f"{pattern}/Cargo.toml")
    }
    for pattern in workspace.get("members", []):
        for member in sorted(root.glob(f"{pattern}/Cargo.toml")):
            if member != manifest and member not in excluded and member.is_file():
                yield member.parent, tomllib.loads(member.read_text(encoding="utf-8"))


def has_bin(manifest, name):
    return any(target["name"] == name for target in manifest.get("bin", []))


def snapshot_package(root: Path) -> str | None:
    fallback = None
    for _, manifest in workspace_packages(root):
        if "snapshot" not in manifest.get("features", {}):
            continue
        name = manifest["package"]["name"]
        if has_bin(manifest, "orbist"):
            return name
        if "gpui" in manifest.get("dependencies", {}):
            fallback = name
    return fallback


def headless_package(root: Path) -> str | None:
    """Discover the standalone headless binary package in the target workspace."""
    for pkg_dir, manifest in workspace_packages(root):
        pkg = manifest.get("package", {})
        name = pkg.get("name")
        if not name:
            continue
        if has_bin(manifest, "orbist-headless"):
            return name
        if (
            name == "orbist-headless"
            and pkg.get("autobins", True)
            and (pkg_dir / "src" / "main.rs").is_file()
        ):
            return name
    return None
