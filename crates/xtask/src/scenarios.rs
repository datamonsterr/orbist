use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

use syn::{Attribute, Expr, Lit, Meta};

use super::read_text;

#[derive(Default)]
struct Counts {
    planned: bool,
    active: usize,
    pending: usize,
    gated: usize,
}

#[derive(Debug, PartialEq, Eq)]
struct Row<'a> {
    line: usize,
    id: &'a str,
    layer: &'a str,
    test: &'a str,
    planned: bool,
    pending: bool,
}

impl Row<'_> {
    fn required(&self) -> bool {
        matches!(self.layer, "scenario" | "tailnet")
    }
}

pub(super) fn check(root: &Path, require_all: bool, no_pending: bool) -> Result<bool, String> {
    let acceptance = read_text(&root.join("docs/acceptance.md"))?;
    let mut cases: BTreeMap<_, _> = acceptance
        .lines()
        .filter_map(case_id)
        .map(|id| (id.to_ascii_uppercase(), Counts::default()))
        .collect();
    if cases.is_empty() {
        return Err("docs/acceptance.md: no acceptance case rows found".to_owned());
    }

    let mut complete = true;
    let mut tests = BTreeMap::new();
    let mut references = BTreeSet::new();
    let mut ids = BTreeSet::new();
    let mut optional_missing = 0;
    for document in files_with_extension(&root.join("docs/edge-cases"), "md")? {
        let source = read_text(&document)?;
        for row in test_cells(&source) {
            let location = format!("{}:{}", relative_path(root, &document).display(), row.line);
            if !row.id.is_empty() && !ids.insert(row.id.to_owned()) {
                eprintln!("{location}: duplicate row {}", row.id);
                complete = false;
            }
            if no_pending && row.pending {
                eprintln!("{location}: {} pending", row.id);
                complete = false;
            }
            let case = row.id.split('-').next().unwrap_or_default();
            if row.planned {
                if row.pending
                    && row.layer == "scenario"
                    && test_reference(row.test).is_some()
                    && let Some(counts) = cases.get_mut(case)
                {
                    counts.planned = true;
                }
                continue;
            }
            let result = verify_test(root, &document, &row, &mut tests);
            if !row.required() {
                if let Err(error) = result {
                    optional_missing += 1;
                    if require_all {
                        eprintln!("{location}: {error}");
                        complete = false;
                    }
                }
                continue;
            }
            let counts = cases
                .get_mut(case)
                .ok_or_else(|| format!("{location}: unknown case {}", row.id))?;
            match result {
                Err(error) => {
                    eprintln!("{location}: {error}");
                    complete = false;
                }
                Ok(status) => {
                    for reference in row.test.split(',').map(str::trim) {
                        if !references.insert(reference.to_owned()) {
                            eprintln!("{location}: duplicate test reference {reference}");
                            complete = false;
                        }
                    }
                    match status {
                        Status::Active if row.layer == "tailnet" => counts.gated += 1,
                        Status::Active => counts.active += 1,
                        Status::Ignored(_) => counts.pending += 1,
                    }
                }
            }
        }
    }
    println!(
        "Scenario coverage (passing-active counts enabled scenarios, verified separately by cargo test)"
    );
    for (case, counts) in cases {
        let written = counts.active + counts.pending + counts.gated;
        println!(
            "{case}: written={written} passing-active={} pending-ignored={} tailnet-gated={}",
            counts.active, counts.pending, counts.gated
        );
        if counts.active + counts.pending == 0 && !counts.planned {
            eprintln!("{case}: missing scenario test");
            complete = false;
        }
    }
    println!("Other layers: {optional_missing} missing test references");
    if no_pending {
        complete &= check_pending(&root.join("crates"))?;
    }
    Ok(complete)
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

fn test_cells(source: &str) -> impl Iterator<Item = Row<'_>> {
    let mut header = None;
    let mut columns = None;
    source.lines().enumerate().filter_map(move |(index, line)| {
        let Some(cells) = table_cells(line) else {
            header = None;
            columns = None;
            return None;
        };
        if let Some((id, layer, test, status, planned)) = columns {
            let value = |column: usize| cells.get(column).copied().unwrap_or_default();
            return Some(Row {
                line: index + 1,
                id: value(id),
                layer: value(layer),
                test: value(test),
                pending: value(status).eq_ignore_ascii_case("pending"),
                planned,
            });
        }
        if cells
            .iter()
            .all(|cell| cell.contains('-') && cell.bytes().all(|byte| matches!(byte, b':' | b'-')))
        {
            columns = header.take();
        } else {
            let column = |key: &str| cells.iter().position(|cell| cell.eq_ignore_ascii_case(key));
            let test = column("test");
            header = test.or_else(|| column("planned test")).map(|target| {
                (
                    column("id").unwrap_or(usize::MAX),
                    column("layer").unwrap_or(usize::MAX),
                    target,
                    column("status").unwrap_or(usize::MAX),
                    test.is_none(),
                )
            });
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
    (matches!(Path::new(path).extension()?.to_str()?, "rs" | "py") && !name.is_empty())
        .then_some((path, name))
}

#[derive(Debug, PartialEq, Eq, Clone)]
enum Status {
    Active,
    Ignored(String),
}

fn ignore_reason(attr: &Attribute) -> Option<String> {
    if !attr.path().is_ident("ignore") {
        return None;
    }
    if let Meta::NameValue(value) = &attr.meta
        && let Expr::Lit(literal) = &value.value
        && let Lit::Str(reason) = &literal.lit
    {
        return Some(reason.value());
    }
    Some(String::new())
}

type Tests = BTreeMap<String, Status>;

fn parse_tests(source: &str) -> Result<Tests, String> {
    let file = syn::parse_file(source).map_err(|error| error.to_string())?;
    let mut tests = Tests::new();
    collect_tests(file.items, &mut tests);
    Ok(tests)
}

fn collect_tests(items: Vec<syn::Item>, tests: &mut Tests) {
    for item in items {
        match item {
            syn::Item::Mod(module) => {
                if let Some((_, nested)) = module.content {
                    collect_tests(nested, tests);
                }
            }
            syn::Item::Fn(function) => {
                if !function.attrs.iter().any(|attr| {
                    attr.path()
                        .segments
                        .last()
                        .is_some_and(|part| part.ident == "test")
                }) {
                    continue;
                }
                let status = function
                    .attrs
                    .iter()
                    .find_map(ignore_reason)
                    .map_or(Status::Active, Status::Ignored);
                tests.insert(function.sig.ident.to_string(), status);
            }
            _ => {}
        }
    }
}

fn verify_test(
    root: &Path,
    document: &Path,
    row: &Row<'_>,
    cache: &mut BTreeMap<PathBuf, Tests>,
) -> Result<Status, String> {
    let mut status = Status::Active;
    for reference in row.test.split(',').map(str::trim) {
        let current = verify_reference(root, document, row, reference, cache)?;
        if matches!(current, Status::Ignored(_)) {
            status = current;
        }
    }
    Ok(status)
}

fn python_tests(path: &Path) -> Result<Tests, String> {
    let inspect = r"import ast, pathlib, sys
tree = ast.parse(pathlib.Path(sys.argv[1]).read_bytes())
for case in tree.body:
    if isinstance(case, ast.ClassDef):
        for item in case.body:
            if isinstance(item, (ast.FunctionDef, ast.AsyncFunctionDef)) and item.name.startswith('test'):
                print(item.name)";
    let result = Command::new("python3")
        .args(["-I", "-c", inspect])
        .arg(path)
        .output()
        .map_err(|error| format!("Cannot inspect Python tests: {error}"))?;
    if !result.status.success() {
        return Err(format!("Cannot parse {}", path.display()));
    }
    Ok(String::from_utf8_lossy(&result.stdout)
        .lines()
        .map(|name| (name.to_owned(), Status::Active))
        .collect())
}

fn verify_reference(
    root: &Path,
    document: &Path,
    row: &Row<'_>,
    reference: &str,
    cache: &mut BTreeMap<PathBuf, Tests>,
) -> Result<Status, String> {
    let (file, name) = test_reference(reference).ok_or_else(|| {
        format!("missing test reference in {reference:?} (expected path.rs::test_name)")
    })?;
    let path = document
        .with_file_name(file)
        .canonicalize()
        .or_else(|_| root.join(file).canonicalize())
        .map_err(|_| format!("missing test file {file}"))?;
    if !path.starts_with(root) {
        return Err(format!("test file escapes the repository: {file}"));
    }
    if row.required()
        && (path.parent() != Some(root.join("crates/sim/tests").as_path())
            || path.extension() != Some(OsStr::new("rs")))
    {
        return Err(format!("scenario outside crates/sim/tests: {file}"));
    }
    let tests = match cache.entry(path) {
        std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
        std::collections::btree_map::Entry::Vacant(entry) => {
            let parsed = if entry.key().extension() == Some(OsStr::new("py")) {
                python_tests(entry.key())?
            } else {
                parse_tests(&read_text(entry.key())?).map_err(|error| format!("{file}: {error}"))?
            };
            entry.insert(parsed)
        }
    };
    let status = tests
        .get(name)
        .ok_or_else(|| format!("missing test fn {name} in {file}"))?;
    if row.required()
        && let Status::Ignored(reason) = status
        && (row.layer == "tailnet" || *reason != format!("pending {}", row.id))
    {
        return Err(format!("invalid ignore for {}: {reason:?}", row.id));
    }
    Ok(status.clone())
}

fn planned(plan: &str) -> Vec<(&str, Vec<&str>)> {
    plan.lines()
        .filter_map(|line| {
            let cells = table_cells(line)?;
            let slice = *cells.first()?;
            let numbered = slice
                .strip_prefix(['A', 'B'])
                .is_some_and(|number| number.parse::<u8>().is_ok());
            let cases = cells.iter().rev().find(|cell| !cell.is_empty())?;
            numbered.then(|| (slice, cases.split(", ").collect()))
        })
        .collect()
}

pub(super) fn engine_plan(root: &Path) -> Result<bool, String> {
    let plan = read_text(&root.join("docs/engine-plan.md"))?;
    let slices = planned(&plan);
    if slices.is_empty() {
        return Err("docs/engine-plan.md: no slice rows found".to_owned());
    }
    let mut sources = Vec::new();
    for document in files_with_extension(&root.join("docs/edge-cases"), "md")? {
        let source = read_text(&document)?;
        sources.push((document, source));
    }
    let cases: BTreeMap<_, _> = sources
        .iter()
        .flat_map(|(document, source)| {
            test_cells(source)
                .filter(|row| !row.planned)
                .map(move |row| (row.id, (document, row)))
        })
        .collect();
    let mut tests = BTreeMap::new();
    let mut failures = 0;
    for (slice, required) in &slices {
        for id in required {
            let found = cases
                .get(id)
                .ok_or_else(|| "no edge-case row".to_owned())
                .and_then(|(document, row)| verify_test(root, document, row, &mut tests));
            let failure = match found {
                Ok(Status::Active) => continue,
                Ok(Status::Ignored(reason)) => format!("test is ignored: {reason:?}"),
                Err(error) => error,
            };
            eprintln!("docs/engine-plan.md: {slice} {id}: {failure}");
            failures += 1;
        }
    }
    println!("{} slices, {failures} failing edge cases", slices.len());
    Ok(failures == 0)
}

#[derive(Default)]
struct Pending(Vec<String>);

impl<'ast> syn::visit::Visit<'ast> for Pending {
    fn visit_attribute(&mut self, attr: &'ast Attribute) {
        if let Some(reason) = ignore_reason(attr)
            && reason.split_whitespace().next() == Some("pending")
        {
            self.0.push(reason);
        }
    }
}

fn check_pending(dir: &Path) -> Result<bool, String> {
    use syn::visit::Visit;
    let mut clean = true;
    for entry in fs::read_dir(dir).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let path = entry.path();
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        if kind.is_dir() {
            clean &= check_pending(&path)?;
        } else if kind.is_file() && path.extension() == Some(OsStr::new("rs")) {
            let source = read_text(&path)?;
            if !source.contains("ignore") {
                continue;
            }
            let file =
                syn::parse_file(&source).map_err(|error| format!("{}: {error}", path.display()))?;
            let mut pending = Pending::default();
            pending.visit_file(&file);
            if !pending.0.is_empty() {
                eprintln!("{}: {} pending ignores", path.display(), pending.0.len());
                clean = false;
            }
        }
    }
    Ok(clean)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gates_only_required_layers_and_rejects_unlisted_pending_tests_in_strict_mode()
    -> Result<(), Box<dyn std::error::Error>> {
        let root = std::env::temp_dir().join(format!("orbist-gate-{}", std::process::id()));
        fs::create_dir(&root)?;
        let root = root.canonicalize()?;
        let edges = root.join("docs/edge-cases");
        let tests = root.join("crates/sim/tests");
        fs::create_dir_all(&edges)?;
        fs::create_dir_all(&tests)?;
        fs::write(root.join("docs/acceptance.md"), "| I01 | journey |")?;
        let file = tests.join("i01_case.rs");
        let source = "#[tokio::test] async fn run() {}\n#[test] fn live() {}";
        fs::write(&file, source)?;
        let table = "| ID | Layer | Test |\n| --- | --- | --- |\n\
            | I01-E01 | scenario | crates/sim/tests/i01_case.rs::run |\n\
            | I01-E02 | tailnet | crates/sim/tests/i01_case.rs::live |\n\
            | I01-E03 | visual | missing.rs::view |";
        let document = edges.join("i01.md");
        fs::write(&document, table)?;
        assert!(check(&root, false, true)?);
        assert!(!check(&root, true, false)?);
        let multiple = table.replace(
            "missing.rs::view",
            "`crates/sim/tests/i01_case.rs::run`, `crates/sim/tests/i01_case.rs::live`",
        );
        fs::write(&document, &multiple)?;
        assert!(check(&root, true, false)?);
        fs::write(&document, multiple.replace("::live`", "::gone`"))?;
        assert!(!check(&root, true, false)?);
        for broken in [
            table.replace("::live", "::gone"),
            table.replace("i01_case.rs::run", "missing.rs::run"),
            table.replace("::run", "::ru"),
        ] {
            fs::write(&document, broken)?;
            assert!(!check(&root, false, false)?);
        }
        fs::write(&document, table)?;
        for ignored in [
            source.replace("#[test]", "#[ignore] #[test]"),
            format!("#[ignore = \"pending I01-E09\"] {source}"),
        ] {
            fs::write(&file, ignored)?;
            assert!(!check(&root, false, false)?);
        }
        for pending in [
            format!("#[ignore = \"pending I01-E01\"] {source}"),
            format!("{source}\n#[test] #[ignore = \"pending future\"] fn extra() {{}}"),
        ] {
            fs::write(&file, pending)?;
            assert!(check(&root, false, false)?);
            assert!(!check(&root, false, true)?);
        }
        fs::remove_dir_all(root)?;
        Ok(())
    }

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
        let cells: Vec<_> = test_cells(docs).map(|row| (row.line, row.test)).collect();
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
    fn reads_layer_and_id_even_when_the_test_cell_is_empty() {
        let doc = "| Layer | ID | Test |\n| --- | --- | --- |\n| scenario | I01-E01 | |\n| tailnet | I01-E02 | run.rs::pair |\n| visual | I01-E03 | missing |";
        let rows: Vec<_> = test_cells(doc).collect();
        assert_eq!(
            rows[0],
            Row {
                line: 3,
                id: "I01-E01",
                layer: "scenario",
                test: "",
                pending: false,
                planned: false,
            }
        );
        assert!(rows[0].required());
        assert!(rows[1].required());
        assert!(!rows[2].required());
    }

    #[test]
    fn reads_the_edge_cases_each_slice_requires() {
        let plan = "| Slice | Depends | Result | Layers | Cases |\n| --- | --- | --- | --- | --- |\n| A01 | - | Start | engine | I01-E17, I01-E18 |\n| Lane | notes | | | x |\n| B02 | B01 | Mask | engine | N03-E01 |";
        assert_eq!(
            super::planned(plan),
            [
                ("A01", vec!["I01-E17", "I01-E18"]),
                ("B02", vec!["N03-E01"])
            ]
        );
    }

    #[test]
    fn binds_ignores_to_exact_test_functions() -> Result<(), String> {
        let source = r##"
            const EXAMPLE: &str = "#[test] fn fake() {}";
            fn helper() {}
            #[ignore = "pending I01-E01"]
            #[tokio::test(start_paused = true)]
            async fn resume() {}
            #[test] fn resume_active() {}
            #[test] #[ignore] fn unrelated() {}
        "##;
        let tests = parse_tests(source)?;
        assert_eq!(tests.len(), 3);
        assert_eq!(
            tests.get("resume"),
            Some(&Status::Ignored("pending I01-E01".into()))
        );
        assert_eq!(tests.get("resume_active"), Some(&Status::Active));
        assert_eq!(
            tests.get("unrelated"),
            Some(&Status::Ignored(String::new()))
        );
        Ok(())
    }

    #[test]
    fn pending_scan_includes_unlisted_nested_tests_only_with_pending_reason()
    -> Result<(), syn::Error> {
        use syn::visit::Visit;
        let source = r#"mod cases {
            #[test] #[ignore = "pending N05-E09"] fn election() {}
            #[test] #[ignore = "manual"] fn other() {}
            const TEXT:&str="pending N06-E01";
        }"#;
        let mut pending = Pending::default();
        pending.visit_file(&syn::parse_file(source)?);
        assert_eq!(pending.0, ["pending N05-E09"]);
        Ok(())
    }
}
