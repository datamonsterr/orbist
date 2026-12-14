use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use ra_ap_rustc_lexer::TokenKind;

use super::{is_comment, read_text, rust_tokens};

pub(super) fn check(root: &Path, require_all: bool) -> Result<bool, String> {
    let acceptance = read_text(&root.join("docs/acceptance.md"))?;
    let cases: Vec<_> = acceptance.lines().filter_map(case_id).collect();
    if cases.is_empty() {
        return Err("docs/acceptance.md: no acceptance case rows found".to_owned());
    }

    let scenarios_dir = root.join("crates/sim/tests");
    let scenario_files = files_with_extension(&scenarios_dir, "rs")?;
    let mut complete = true;
    for case in cases {
        let case = case.to_ascii_uppercase();
        let prefix = format!("{}_", case.to_ascii_lowercase());
        let matching_file = scenario_files.iter().find(|path| {
            path.file_name()
                .is_some_and(|name| name.as_encoded_bytes().starts_with(prefix.as_bytes()))
        });
        if let Some(file) = matching_file {
            println!("{case}: found {}", relative_path(root, file).display());
        } else {
            println!("{case}: missing crates/sim/tests/{prefix}*.rs");
            complete = false;
        }
    }

    for document in files_with_extension(&root.join("docs/edge-cases"), "md")? {
        let source = read_text(&document)?;
        let document_path = relative_path(root, &document).display();
        for (line, cell) in test_cells(&source) {
            match verify_test(root, &document, cell) {
                Ok(test) => println!("{document_path}:{line}: found {test}"),
                Err(error) => {
                    println!("{document_path}:{line}: {error}");
                    complete = false;
                }
            }
        }
    }
    Ok(complete || !require_all)
}

fn relative_path<'a>(root: &Path, path: &'a Path) -> &'a Path {
    path.strip_prefix(root).unwrap_or(path)
}

fn files_with_extension(dir: &Path, extension: &str) -> Result<Vec<PathBuf>, String> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("{}: {error}", dir.display())),
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry
            .map_err(|error| format!("{}: {error}", dir.display()))?
            .path();
        if path.extension() == Some(OsStr::new(extension)) && path.is_file() {
            files.push(path);
        }
    }
    files.sort_unstable();
    Ok(files)
}

fn table_cells(line: &str) -> Option<Vec<&str>> {
    let line = line.trim();
    let row = line.strip_prefix('|').unwrap_or(line);
    let mut cells = Vec::new();
    let mut start = 0;
    let mut escaped = false;
    for (offset, ch) in row.char_indices() {
        if ch == '|' && !escaped {
            cells.push(row[start..offset].trim());
            start = offset + 1;
        }
        escaped = ch == '\\' && !escaped;
    }
    if cells.is_empty() && row == line {
        return None;
    }
    if start < row.len() {
        cells.push(row[start..].trim());
    }
    Some(cells)
}

fn case_id(line: &str) -> Option<&str> {
    let cells = table_cells(line)?;
    let first = *cells.first()?;
    let id = if let Some(link) = first.strip_prefix('[') {
        link.split_once("](")?.0
    } else {
        first
    };
    matches!(
        id.as_bytes(),
        [
            b'I' | b'N' | b'R' | b'i' | b'n' | b'r',
            b'0'..=b'9',
            b'0'..=b'9'
        ]
    )
    .then_some(id)
}

fn test_cells(source: &str) -> impl Iterator<Item = (usize, &str)> {
    let mut header_column = None;
    let mut test_column = None;
    source.lines().enumerate().filter_map(move |(index, line)| {
        let Some(cells) = table_cells(line) else {
            header_column = None;
            test_column = None;
            return None;
        };
        if let Some(column) = test_column {
            let test = cells.get(column).copied().unwrap_or_default();
            return Some((index + 1, test));
        }
        if cells
            .iter()
            .all(|cell| cell.contains('-') && cell.bytes().all(|byte| matches!(byte, b':' | b'-')))
        {
            test_column = header_column.take();
        } else {
            header_column = cells
                .iter()
                .position(|cell| cell.eq_ignore_ascii_case("Test"));
        }
        None
    })
}

fn test_reference(cell: &str) -> Option<(&str, &str)> {
    let cell = cell.trim_matches('`');
    let (path, name) = if let Some(link) = cell.strip_prefix('[') {
        let (label, target) = link.strip_suffix(')')?.split_once("](")?;
        target.split_once('#').unwrap_or((target, label))
    } else {
        cell.split_once("::").or_else(|| cell.split_once('#'))?
    };
    let path = path.trim_matches(['`', '<', '>']);
    let name = name.trim().trim_matches('`');
    let name = name.strip_prefix("fn ").unwrap_or(name);
    let name = name.strip_suffix("()").unwrap_or(name);
    (Path::new(path).extension() == Some(OsStr::new("rs")) && !name.is_empty())
        .then_some((path, name))
}

fn verify_test(root: &Path, document: &Path, cell: &str) -> Result<String, String> {
    let (file, name) = test_reference(cell).ok_or_else(|| {
        format!("missing test reference in {cell:?} (expected path.rs::test_name)")
    })?;
    let path = document
        .with_file_name(file)
        .canonicalize()
        .or_else(|_| root.join(file).canonicalize())
        .map_err(|_| format!("missing test file {file}"))?;
    if !path.starts_with(root) {
        return Err(format!("test file escapes the repository: {file}"));
    }
    if !has_function(&read_text(&path)?, name) {
        return Err(format!("missing fn {name} in {file}"));
    }
    Ok(format!("{file}::{name}"))
}

fn has_function(source: &str, expected: &str) -> bool {
    let tokens: Vec<_> = rust_tokens(source)
        .filter(|(kind, _)| *kind != TokenKind::Whitespace && !is_comment(*kind))
        .collect();
    tokens.windows(3).any(|tokens| {
        matches!(
            tokens,
            [(TokenKind::Ident, "fn"), (TokenKind::Ident | TokenKind::RawIdent, name), (TokenKind::OpenParen | TokenKind::Lt, _)]
                if *name == expected
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_acceptance_rows_in_order() {
        let acceptance = "| Case | Required verification |\n\
            | --- | --- |\n\
            | [I01](product.md#i01) | Submit work |\n\
            | [N07](product.md#n07) | Measure limits |\n\
            | R02 | Run CI |";
        let cases: Vec<_> = acceptance.lines().filter_map(case_id).collect();
        assert_eq!(cases, ["I01", "N07", "R02"]);
    }

    #[test]
    fn reads_test_columns_and_keeps_pending_cells() {
        let docs = "| Edge case | Test |\n\
            | :--- | ---: |\n\
            | a \\| b | `crates/sim/tests/i01_replay.rs::resume` |\n\
            | Empty | |\n\
            \n\
            Notes | Test\n\
            --- | ---\n\
            Without borders | `second.rs::another`";
        let cells: Vec<_> = test_cells(docs).collect();
        assert_eq!(
            cells,
            [
                (3, "`crates/sim/tests/i01_replay.rs::resume`"),
                (4, ""),
                (8, "`second.rs::another`")
            ]
        );
    }

    #[test]
    fn accepts_code_and_link_references() {
        assert_eq!(
            test_reference("`crates/sim/tests/i01_replay.rs::resume`"),
            Some(("crates/sim/tests/i01_replay.rs", "resume"))
        );
        assert_eq!(
            test_reference("[`resume`](../../crates/sim/tests/i01_replay.rs)"),
            Some(("../../crates/sim/tests/i01_replay.rs", "resume"))
        );
        assert_eq!(
            test_reference("[source](replay.rs#resume)"),
            Some(("replay.rs", "resume"))
        );
        assert_eq!(test_reference("pending"), None);
    }

    #[test]
    fn matches_exact_function_tokens() {
        let source = r#"
            const EXAMPLE: &str = "fn example() {}";
            /* fn commented_out() {} */
            pub fn
                resume<T>() {}
        "#;
        assert!(has_function(source, "resume"));
        for name in ["example", "commented_out", "res"] {
            assert!(!has_function(source, name));
        }
    }
}
