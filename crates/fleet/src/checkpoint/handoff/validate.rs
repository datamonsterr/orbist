use std::path::{Component, Path};

use orbist_remote::handoff::{
    HandoffError, HandoffRefusal, LinkPaths, MAX_HANDOFF_COMMITS, SensitivePathPolicy, escapes,
    hex_valid, safe_path,
};

use super::hardening::{GitOptions, GitRunner, Hardened, user_filter_drivers};
use super::{invalid, single_line};

const MAX_LINK_TARGET_BYTES: usize = 4096;
const MAX_SYMLINKS: usize = 20_000;

pub(super) struct DiffEntry {
    pub(super) path: String,
    pub(super) mode: String,
    pub(super) oid: String,
    pub(super) added: bool,
    pub(super) old_mode: String,
}

pub(super) struct RangeLinks {
    pub(super) paths: std::collections::BTreeSet<String>,
    pub(super) changed: Vec<(String, String)>,
    pub(super) names: Vec<String>,
}

fn oid_valid(oid: &str) -> bool {
    orbist_trace::skip!("Pure object id format check");
    matches!(oid.len(), 40 | 64) && hex_valid(oid, oid.len())
}

pub(super) fn parse_diff(bytes: &[u8]) -> Result<Vec<DiffEntry>, HandoffError> {
    orbist_trace::skip!("Pure parser of the git diff listing; paths are not traced");
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if bytes.last() != Some(&0) {
        return Err(invalid("Incomplete snapshot diff."));
    }
    let text = std::str::from_utf8(bytes).map_err(|_| invalid("Snapshot diff is not UTF-8."))?;
    let mut fields = text[..text.len() - 1].split('\0');
    let mut entries = Vec::new();
    while let Some(header) = fields.next() {
        let path = fields
            .next()
            .ok_or_else(|| invalid("Incomplete snapshot diff record."))?;
        let parts: Vec<_> = header.strip_prefix(':').unwrap_or("").split(' ').collect();
        if parts.len() != 5
            || !matches!(
                parts[0],
                "000000" | "100644" | "100755" | "120000" | "160000"
            )
            || !matches!(
                parts[1],
                "000000" | "100644" | "100755" | "120000" | "160000"
            )
            || !oid_valid(parts[2])
            || !oid_valid(parts[3])
            || parts[2].len() != parts[3].len()
            || !matches!(parts[4], "A" | "M" | "D" | "T")
            || (parts[0] == "000000") != parts[2].bytes().all(|b| b == b'0')
            || (parts[1] == "000000") != parts[3].bytes().all(|b| b == b'0')
            || (parts[4] == "A") != (parts[0] == "000000")
            || (parts[4] == "D") != (parts[1] == "000000")
            || path.is_empty()
            || !Path::new(path)
                .components()
                .all(|c| matches!(c, Component::Normal(_)))
        {
            return Err(invalid("Invalid snapshot diff record."));
        }
        if parts[1] == "160000" || parts[0] == "160000" {
            return Err(HandoffError::new(
                HandoffRefusal::UnsupportedWorkspace,
                format!("Unsupported gitlink or submodule entry at {path}."),
            ));
        }
        entries.push(DiffEntry {
            path: path.to_owned(),
            mode: parts[1].to_owned(),
            oid: parts[3].to_owned(),
            added: parts[4] == "A",
            old_mode: parts[0].to_owned(),
        });
    }
    Ok(entries)
}

pub(super) fn check_range(
    git: &GitRunner,
    cwd: &Path,
    snapshot: &str,
    prerequisites: &[String],
    policy: &SensitivePathPolicy,
) -> Result<RangeLinks, HandoffError> {
    orbist_trace::skip!(
        "Range validation whose refusal is returned and recorded by the handoff caller"
    );
    let max = format!("--max-count={}", MAX_HANDOFF_COMMITS + 1);
    let mut args = vec!["rev-list", max.as_str(), snapshot, "--not"];
    args.extend(prerequisites.iter().map(String::as_str));
    let commits = git.run(cwd, &args, &GitOptions::default())?.stdout_text()?;
    let count = commits.lines().count();
    if count > MAX_HANDOFF_COMMITS {
        return Err(HandoffError::new(
            HandoffRefusal::PackTooLarge,
            format!(
                "A handoff carries at most {MAX_HANDOFF_COMMITS} commits; push the history first."
            ),
        ));
    }
    if count == 0 {
        return Err(invalid("The handoff carries no commit."));
    }
    let diff = git.run(
        cwd,
        &[
            "diff-tree",
            "--stdin",
            "--no-commit-id",
            "-r",
            "-z",
            "-m",
            "--root",
            "--no-renames",
            "--no-ext-diff",
            "--no-abbrev",
        ],
        &GitOptions {
            stdin: Some(commits.as_bytes()),
            ..Default::default()
        },
    )?;
    let mut links = RangeLinks {
        paths: std::collections::BTreeSet::new(),
        changed: Vec::new(),
        names: Vec::new(),
    };
    for entry in parse_diff(&diff.stdout_bytes)? {
        links.paths.insert(entry.path.clone());
        if entry.mode != "000000" && policy.blocks(&entry.path) {
            return Err(HandoffError::new(
                HandoffRefusal::SensitivePathBlocked,
                format!(
                    "{} looks like a credential or secret file; it does not leave this machine.",
                    entry.path
                ),
            ));
        }
        if matches!(entry.mode.as_str(), "100644" | "100755") && !safe_path(&entry.path) {
            return Err(invalid(format!("Unsafe repository path: {}.", entry.path)));
        }
        if (entry.mode == "120000" || entry.old_mode == "120000")
            && !links.names.contains(&entry.path)
        {
            links.names.push(entry.path.clone());
        }
        if entry.mode == "120000"
            && !links
                .changed
                .contains(&(entry.path.clone(), entry.oid.clone()))
        {
            links.changed.push((entry.path, entry.oid));
        }
    }
    Ok(links)
}

pub(super) fn check_symlinks(
    git: &GitRunner,
    cwd: &Path,
    trees: &[&str],
    range: &RangeLinks,
) -> Result<(), HandoffError> {
    orbist_trace::skip!(
        "Symlink validation whose refusal is returned and recorded by the handoff caller"
    );
    let mut links: Vec<(String, String)> = range.changed.clone();
    for tree in trees {
        let listing = git.run(
            cwd,
            &["ls-tree", "-r", "-z", "--full-tree", tree],
            &GitOptions::default(),
        )?;
        for record in listing
            .stdout_bytes
            .split(|b| *b == 0)
            .filter(|r| !r.is_empty())
        {
            let record = std::str::from_utf8(record)
                .map_err(|_| invalid("Non-UTF-8 path in a carried tree."))?;
            let (meta, path) = record
                .split_once('\t')
                .ok_or_else(|| invalid("Invalid tree entry."))?;
            if let Some(oid) = meta.strip_prefix("120000 blob ") {
                let link = (path.to_owned(), oid.to_owned());
                if !links.contains(&link) {
                    links.push(link);
                }
            }
        }
    }
    if links.is_empty() {
        return Ok(());
    }
    if links.len() > MAX_SYMLINKS {
        return Err(invalid("The carried trees hold too many symlinks."));
    }
    let targets = read_blobs(git, cwd, &links)?;
    let link_paths = LinkPaths::new(
        links
            .iter()
            .map(|(path, _)| path.as_str())
            .chain(range.names.iter().map(String::as_str)),
    );
    for ((path, _), target) in links.iter().zip(&targets) {
        if escapes(&link_paths, path, target) {
            return Err(HandoffError::new(
                HandoffRefusal::SymlinkEscape,
                format!("Symlink {path} points outside the worktree or through another symlink."),
            ));
        }
    }
    Ok(())
}

fn read_blobs(
    git: &GitRunner,
    cwd: &Path,
    links: &[(String, String)],
) -> Result<Vec<Vec<u8>>, HandoffError> {
    orbist_trace::skip!("Reads blob contents for symlink validation; the contents are not traced");
    let mut stdin = String::new();
    for (_, oid) in links {
        stdin.push_str(oid);
        stdin.push('\n');
    }
    let out = git.run(
        cwd,
        &["cat-file", "--batch"],
        &GitOptions {
            stdin: Some(stdin.as_bytes()),
            ..Default::default()
        },
    )?;
    let mut rest = out.stdout_bytes.as_slice();
    let mut blobs = Vec::with_capacity(links.len());
    for (path, oid) in links {
        let bad = || invalid(format!("Cannot read the target of symlink {path}."));
        let end = rest.iter().position(|b| *b == b'\n').ok_or_else(bad)?;
        let header = std::str::from_utf8(&rest[..end]).map_err(|_| bad())?;
        let mut fields = header.split(' ');
        let (Some(got), Some("blob"), Some(size), None) =
            (fields.next(), fields.next(), fields.next(), fields.next())
        else {
            return Err(bad());
        };
        let size: usize = size.parse().map_err(|_| bad())?;
        if got != oid || size > MAX_LINK_TARGET_BYTES || rest.len() < end + 1 + size + 1 {
            return Err(bad());
        }
        blobs.push(rest[end + 1..end + 1 + size].to_vec());
        rest = &rest[end + 1 + size + 1..];
    }
    Ok(blobs)
}

pub(super) fn refuse_filtered_paths(hardened: &Hardened, cwd: &Path) -> Result<(), HandoffError> {
    orbist_trace::skip!(
        "Filtered path validation whose refusal is returned and recorded by the handoff caller"
    );
    let drivers = user_filter_drivers(&hardened.user, cwd)?;
    if drivers.is_empty() {
        return Ok(());
    }
    let top = single_line(&hardened.run, cwd, &["rev-parse", "--show-toplevel"])?;
    let root = Path::new(&top);
    let listing = hardened.run.run(
        root,
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
        &GitOptions::default(),
    )?;
    if listing.stdout_bytes.is_empty() {
        return Ok(());
    }
    let paths = String::from_utf8(listing.stdout_bytes)
        .map_err(|_| invalid("Non-UTF-8 path in the checkout."))?;
    let attrs = hardened.user.run(
        root,
        &["check-attr", "-z", "--stdin", "filter"],
        &GitOptions {
            stdin: Some(paths.as_bytes()),
            ..Default::default()
        },
    )?;
    let fields: Vec<&[u8]> = attrs.stdout_bytes.split(|b| *b == 0).collect();
    for record in fields.chunks(3) {
        let [path, _, value] = record else { continue };
        if let Ok(value) = std::str::from_utf8(value)
            && drivers.iter().any(|d| d == value)
        {
            return Err(HandoffError::new(
                HandoffRefusal::FilteredContent,
                format!(
                    "{} goes through the {value} filter, which a handoff does not run.",
                    String::from_utf8_lossy(path)
                ),
            ));
        }
    }
    Ok(())
}
