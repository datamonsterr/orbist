use std::{env, fs, io};

fn main() -> io::Result<()> {
    const KEY: &str = "../../packaging/minisign.pub";
    println!("cargo:rerun-if-env-changed=ORBIST_UPDATE_PUBLIC_KEY");
    println!("cargo:rerun-if-changed={KEY}");
    let key = match env::var("ORBIST_UPDATE_PUBLIC_KEY") {
        Ok(value) => value,
        Err(_) => match fs::read_to_string(KEY) {
            Ok(value) => value,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        },
    };
    if let Some(line) = key.trim().lines().last() {
        println!("cargo:rustc-env=ORBIST_EMBEDDED_UPDATE_KEY={line}");
    }
    Ok(())
}
