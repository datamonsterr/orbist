mod release;
mod reuse;
mod scenarios;
mod snapshot;
mod verdicts;

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::process::{Command, ExitCode};

use ra_ap_rustc_lexer::{FrontmatterAllowed, TokenKind, strip_shebang, tokenize};

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    match run(&args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: &[OsString]) -> Result<bool, String> {
    let (root, args) = match args {
        [flag, path, args @ ..] if flag == "--root" => (Path::new(path), args),
        _ => (
            Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../..")),
            args,
        ),
    };
    let root = root
        .canonicalize()
        .map_err(|error| format!("Cannot resolve the workspace root: {error}"))?;
    match args {
        [command] if command == "no-comments" => no_comments(&root),
        [command] if command == "scenarios" => scenarios::check(&root, false, false),
        [command, flag] if command == "scenarios" && flag == "--require-all" => {
            scenarios::check(&root, true, false)
        }
        [command, flag] if command == "scenarios" && flag == "--no-pending" => {
            scenarios::check(&root, false, true)
        }
        [command] if command == "engine-plan" => scenarios::engine_plan(&root),
        [command, names @ ..] if command == "snapshot" => snapshot::capture(&root, names),
        [command] if command == "verdicts" => verdicts::check(&root),
        [command] if command == "release-boundary" => release::check(&root),
        [command] if command == "reuse" => reuse::check(&root, &root),
        [command, checkout] if command == "reuse" => reuse::check(&root, Path::new(checkout)),
        _ => Err(
            "Usage: cargo xtask [--root checkout] no-comments | scenarios [--require-all | --no-pending] | engine-plan | snapshot [STATE ...] | verdicts | release-boundary | reuse [checkout]"
                .to_owned(),
        ),
    }
}

fn no_comments(root: &Path) -> Result<bool, String> {
    let tracked = Command::new("git")
        .args(["ls-files", "--deduplicate", "-z", "--", "*.rs"])
        .current_dir(root)
        .output()
        .map_err(|error| format!("Cannot run git ls-files: {error}"))?;
    if !tracked.status.success() {
        return Err(format!(
            "git ls-files failed: {}",
            String::from_utf8_lossy(&tracked.stderr).trim()
        ));
    }

    let mut clean = true;
    for path in tracked
        .stdout
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
    {
        #[cfg(unix)]
        let path = {
            use std::ffi::OsStr;
            use std::os::unix::ffi::OsStrExt;
            Path::new(OsStr::from_bytes(path))
        };
        #[cfg(not(unix))]
        let path = Path::new(
            std::str::from_utf8(path)
                .map_err(|error| format!("Git returned a path that is not UTF-8: {error}"))?,
        );
        let source = match read_text(&root.join(path)) {
            Ok(source) => source,
            Err(error) => {
                eprintln!("{error}");
                clean = false;
                continue;
            }
        };
        for line in comment_lines(&source) {
            eprintln!("{}:{line}: Rust comment", path.display());
            clean = false;
        }
    }
    Ok(clean)
}

fn read_text(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| format!("{}: {error}", path.display()))
}

fn rust_tokens(source: &str) -> impl Iterator<Item = (TokenKind, &str)> {
    let source = source.trim_start_matches('\u{feff}');
    let source = &source[strip_shebang(source).unwrap_or(0)..];
    let mut offset = 0;
    tokenize(source, FrontmatterAllowed::Yes).map(move |token| {
        let start = offset;
        offset += token.len as usize;
        (token.kind, &source[start..offset])
    })
}

fn is_comment(kind: TokenKind) -> bool {
    matches!(
        kind,
        TokenKind::LineComment { .. } | TokenKind::BlockComment { .. }
    )
}

fn comment_lines(source: &str) -> impl Iterator<Item = usize> {
    let mut line = 1;
    rust_tokens(source).filter_map(move |(kind, text)| {
        let start_line = line;
        line += text.bytes().filter(|byte| *byte == b'\n').count();
        is_comment(kind).then_some(start_line)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_line_block_and_doc_comments() {
        let source = "#!/bin/rust-script\r\n//! inner\r\n/// outer\nfn main() { /* block */ } // end\n/** doc block */";
        assert_eq!(comment_lines(source).collect::<Vec<_>>(), [2, 3, 4, 4, 5]);
    }

    #[test]
    fn finds_nested_and_unterminated_block_comments() {
        let source = "/* outer\n  /* inner */\n*/\nfn main() {}\n/* unterminated";
        assert_eq!(comment_lines(source).collect::<Vec<_>>(), [1, 5]);
    }

    #[test]
    fn ignores_comment_text_in_literals() {
        let source = r##"
            const URL: &str = "https://example.test/* literal */";
            const MULTILINE: &str = r#"line one
                //! also a literal"#;
            const BYTES: &[u8] = br#"// raw bytes"#;
            const C_TEXT: &core::ffi::CStr = c"/* not a comment */";
            const SLASH: char = '/';
            const BYTE: u8 = b'/';
            fn borrow<'a>(s: &'a str) -> &'a str { s }
        "##;
        assert_eq!(comment_lines(source).next(), None);
    }
}
