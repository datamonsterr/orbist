use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

pub const DEVICE_ID_FILE: &str = "environment-id";

#[must_use]
pub const fn is_ecmascript_whitespace(ch: char) -> bool {
    orbist_trace::skip!(
        "is_ecmascript_whitespace is a pure read over its arguments and records nothing"
    );
    matches!(
        ch,
        '\u{0009}'
            | '\u{000A}'
            | '\u{000B}'
            | '\u{000C}'
            | '\u{000D}'
            | '\u{0020}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

fn valid_segment(value: &str) -> bool {
    orbist_trace::skip!(
        "valid_segment is a pure decision or conversion and the caller records the outcome"
    );
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn read_persisted(path: &Path) -> io::Result<Option<String>> {
    orbist_trace::skip!(
        "read_persisted is a storage helper and its caller records the resulting transition"
    );
    match fs::read_to_string(path) {
        Ok(raw) => {
            let trimmed = raw.trim_matches(is_ecmascript_whitespace);
            Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn open_private_new(path: &Path) -> io::Result<fs::File> {
    orbist_trace::skip!(
        "open_private_new is a storage helper and its caller records the resulting transition"
    );
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

fn persist(dir: &Path, path: &Path, value: &str, recover: bool) -> io::Result<()> {
    orbist_trace::skip!(
        "persist is a storage helper and its caller records the resulting transition"
    );
    let temp = dir.join(format!(".{DEVICE_ID_FILE}-{value}"));
    let result = (|| {
        let mut file = open_private_new(&temp)?;
        file.write_all(format!("{value}\n").as_bytes())?;
        file.sync_all()?;
        let destination = if recover {
            PathBuf::from(format!("{}.recovery", path.display()))
        } else {
            path.to_path_buf()
        };
        match fs::hard_link(&temp, &destination) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        if recover {
            fs::remove_file(&temp)?;
            fs::copy(&destination, &temp)?;
            fs::rename(&temp, path)?;
        }
        Ok(())
    })();
    if temp.exists() {
        let _removed = fs::remove_file(&temp);
    }
    result
}

pub fn device_id(data_dir: &Path, generate: impl FnOnce() -> String) -> io::Result<String> {
    orbist_trace::skip!("Pure derivation of an identifier from the persisted identity");
    let path = data_dir.join(DEVICE_ID_FILE);
    if let Some(id) = read_persisted(&path)? {
        return Ok(id);
    }
    let generated = generate();
    if !valid_segment(&generated) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "generated device id contains unsupported characters",
        ));
    }
    persist(data_dir, &path, &generated, false)?;
    if let Some(id) = read_persisted(&path)? {
        return Ok(id);
    }
    persist(data_dir, &path, &generated, true)?;
    read_persisted(&path)?.ok_or_else(|| {
        io::Error::other(format!(
            "device id file is missing or empty after initialization at '{}'",
            path.display()
        ))
    })
}
