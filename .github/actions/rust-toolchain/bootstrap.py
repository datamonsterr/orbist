"""Install rustup on the two Linux x86_64 runners without system packages."""

import hashlib
from pathlib import Path
import subprocess
import tempfile

URL = "https://static.rust-lang.org/rustup/archive/1.29.0/x86_64-unknown-linux-gnu/rustup-init"
SHA256 = "4acc9acc76d5079515b46346a485974457b5a79893cfb01112423c89aeb5aa10"

with tempfile.TemporaryDirectory() as directory:
    installer = Path(directory) / "rustup-init"
    subprocess.run(["curl", "-fsSL", "--retry", "3", URL, "-o", installer], check=True)
    if hashlib.sha256(installer.read_bytes()).hexdigest() != SHA256:
        raise SystemExit("rustup-init checksum mismatch")
    installer.chmod(0o700)
    subprocess.run([installer, "-y", "--no-modify-path", "--default-toolchain", "none"], check=True)
