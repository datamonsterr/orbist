use std::env;
use std::fs;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::thread;

use orbist_remote::handoff::{HandoffError, HandoffRefusal};

pub const HARDENED_CONFIG: [(&str, &str); 12] = [
    ("protocol.allow", "never"),
    ("core.fsmonitor", "false"),
    ("core.protectHFS", "true"),
    ("core.protectNTFS", "true"),
    ("filter.lfs.smudge", ""),
    ("filter.lfs.clean", ""),
    ("filter.lfs.process", ""),
    ("filter.lfs.required", "false"),
    ("commit.gpgSign", "false"),
    ("tag.gpgSign", "false"),
    ("log.showSignature", "false"),
    ("submodule.recurse", "false"),
];

pub const VALIDATION_CONFIG: [(&str, &str); 1] = [("core.symlinks", "false")];

pub const HARDENED_ENV: [(&str, &str); 8] = [
    ("GIT_CONFIG_GLOBAL", "/dev/null"),
    ("GIT_CONFIG_SYSTEM", "/dev/null"),
    ("GIT_CONFIG_NOSYSTEM", "1"),
    ("GIT_ATTR_NOSYSTEM", "1"),
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_NO_REPLACE_OBJECTS", "1"),
    ("GIT_NO_LAZY_FETCH", "1"),
    ("GCM_INTERACTIVE", "never"),
];

const NON_INTERACTIVE_ENV: [(&str, &str); 3] = [
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GIT_NO_LAZY_FETCH", "1"),
    ("GCM_INTERACTIVE", "never"),
];

const ENV_REMOVE: [&str; 12] = [
    "GIT_CONFIG_PARAMETERS",
    "GIT_CONFIG",
    "GIT_CONFIG_COUNT",
    "GIT_EXTERNAL_DIFF",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_QUARANTINE_PATH",
    "GIT_COMMON_DIR",
    "GIT_HOOKS_PATH",
];

const FILTER_BLANKS: [(&str, &str); 4] = [
    ("clean", ""),
    ("smudge", ""),
    ("process", ""),
    ("required", "false"),
];

const MAX_FILTER_DRIVERS: usize = 256;
const MAX_STDERR_BYTES: usize = 64 * 1024;
const USER_CONTENT_SETTINGS: &str = r"^core\.(autocrlf|eol|safecrlf|attributesfile|excludesfile|precomposeunicode|checkroundtripencoding)$";
const USER_PATH_SETTINGS: [&str; 2] = ["core.attributesfile", "core.excludesfile"];

#[cfg(windows)]
struct EmptyHooks(PathBuf);

#[cfg(windows)]
impl Drop for EmptyHooks {
    fn drop(&mut self) {
        orbist_trace::skip!("Drop-time removal of an empty hooks folder");
        drop(fs::remove_dir(&self.0));
    }
}

type Keep = Option<Arc<dyn std::any::Any + Send + Sync>>;

#[derive(Clone)]
pub struct GitRunner {
    config_args: Vec<String>,
    env: Vec<(String, String)>,
    _keep: Keep,
}

#[derive(Default)]
pub struct GitOptions<'a> {
    pub stdin: Option<&'a [u8]>,
    pub extra_env: &'a [(String, String)],
    pub allow_non_zero_exit: bool,
    pub max_stdout: Option<usize>,
}

pub struct GitOutput {
    pub exit_code: Option<i32>,
    pub stdout_bytes: Vec<u8>,
    pub stderr: String,
    pub stdout_truncated: bool,
}

impl GitOutput {
    #[must_use]
    pub fn success(&self) -> bool {
        orbist_trace::skip!("Pure git exit predicate");
        self.exit_code == Some(0) && !self.stdout_truncated
    }

    pub fn stdout_text(&self) -> Result<String, HandoffError> {
        orbist_trace::skip!("Pure conversion of git output to text; the text is not traced");
        String::from_utf8(self.stdout_bytes.clone()).map_err(|_| {
            HandoffError::new(
                HandoffRefusal::InvalidHandoff,
                "Git returned non-UTF-8 output.",
            )
        })
    }
}

pub struct Hardened {
    pub run: GitRunner,
    pub validate: GitRunner,
    pub user: GitRunner,
}

impl GitRunner {
    fn from_profile(
        config: &[(String, String)],
        env_pairs: &[(String, String)],
        keep: Keep,
    ) -> Self {
        orbist_trace::skip!("Pure git runner construction from a profile");
        let config_args = config
            .iter()
            .flat_map(|(k, v)| ["-c".to_owned(), format!("{k}={v}")])
            .collect();
        Self {
            config_args,
            env: env_pairs.to_vec(),
            _keep: keep,
        }
    }

    pub fn run(
        &self,
        cwd: &Path,
        args: &[&str],
        opts: &GitOptions<'_>,
    ) -> Result<GitOutput, HandoffError> {
        orbist_trace::skip!(
            "Frequent git subprocess runner; arguments, environment and output are not traced"
        );
        let mut cmd = Command::new("git");
        for key in ENV_REMOVE {
            cmd.env_remove(key);
        }
        for (key, _) in env::vars_os() {
            if let Some(name) = key.to_str()
                && (name.starts_with("GIT_CONFIG_KEY_") || name.starts_with("GIT_CONFIG_VALUE_"))
            {
                cmd.env_remove(&key);
            }
        }
        for (key, value) in &self.env {
            cmd.env(key, value);
        }
        for (key, value) in opts.extra_env {
            cmd.env(key, value);
        }
        cmd.args(&self.config_args);
        cmd.arg("-C").arg(cwd);
        cmd.args(args);
        cmd.stdin(if opts.stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());

        let mut child = cmd.spawn().map_err(|err| {
            HandoffError::new(
                HandoffRefusal::Failed,
                format!("Failed to spawn git: {err}"),
            )
        })?;

        let stdin_pipe = child.stdin.take();
        let stdout_pipe = child.stdout.take();
        let stderr_pipe = child.stderr.take();

        let (stdout_bytes, stdout_truncated, stderr_bytes) = thread::scope(|scope| {
            let stdin_data = opts.stdin;
            let writer = scope.spawn(move || {
                if let (Some(mut pipe), Some(bytes)) = (stdin_pipe, stdin_data) {
                    drop(pipe.write_all(bytes));
                }
            });
            let err_reader = scope.spawn(move || read_bounded(stderr_pipe, Some(MAX_STDERR_BYTES)));
            let (out_bytes, truncated) = read_bounded(stdout_pipe, opts.max_stdout);
            if truncated {
                drop(child.kill());
            }
            drop(writer.join());
            let (err_bytes, _) = err_reader.join().unwrap_or_else(|_| (Vec::new(), false));
            (out_bytes, truncated, err_bytes)
        });

        let status = child.wait().map_err(|err| {
            HandoffError::new(
                HandoffRefusal::Failed,
                format!("Failed waiting for git: {err}"),
            )
        })?;
        let stderr = String::from_utf8_lossy(&stderr_bytes).into_owned();
        let out = GitOutput {
            exit_code: status.code(),
            stdout_bytes,
            stderr,
            stdout_truncated,
        };
        if !opts.allow_non_zero_exit && !out.stdout_truncated && !out.success() {
            return Err(HandoffError::new(
                HandoffRefusal::Failed,
                format!("git {} failed: {}", args.join(" "), out.stderr.trim()),
            ));
        }
        Ok(out)
    }
}

fn read_bounded<R: Read>(pipe: Option<R>, limit: Option<usize>) -> (Vec<u8>, bool) {
    orbist_trace::skip!("Bounded pipe reader for git output; the bytes are not traced");
    let Some(pipe) = pipe else {
        return (Vec::new(), false);
    };
    read_stream_bounded(pipe, limit)
}

fn read_stream_bounded<R: Read>(mut reader: R, limit: Option<usize>) -> (Vec<u8>, bool) {
    orbist_trace::skip!("Bounded stream reader for git output; the bytes are not traced");
    match limit {
        None => {
            let mut buf = Vec::new();
            drop(reader.read_to_end(&mut buf));
            (buf, false)
        }
        Some(cap) => {
            let mut buf = Vec::new();
            let mut limited = reader.take(u64::try_from(cap).unwrap_or(u64::MAX).saturating_add(1));
            drop(limited.read_to_end(&mut buf));
            if buf.len() > cap {
                buf.truncate(cap);
                (buf, true)
            } else {
                (buf, false)
            }
        }
    }
}

#[cfg(windows)]
fn hooks_path() -> Result<(String, Keep), HandoffError> {
    orbist_trace::skip!("Creates an empty hooks folder for the hardened git profile");
    let id = orbist_remote::handoff::generate_handoff_id()?;
    let dir = env::temp_dir().join(format!("orbist-handoff-hooks-{id}"));
    fs::create_dir(&dir).map_err(|e| {
        HandoffError::new(
            HandoffRefusal::Failed,
            format!("Cannot create empty hooks folder: {e}"),
        )
    })?;
    let path = dir
        .to_str()
        .ok_or_else(|| {
            HandoffError::new(
                HandoffRefusal::InvalidHandoff,
                "Non-UTF-8 temporary folder.",
            )
        })?
        .to_owned();
    Ok((path, Some(Arc::new(EmptyHooks(dir)))))
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    orbist_trace::skip!("Pure pair conversion for git profile settings");
    list.iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

pub fn harden(cwd: &Path, extra_env: &[(String, String)]) -> Result<Hardened, HandoffError> {
    orbist_trace::skip!(
        "Builds the hardened git profile; environment and settings values are not traced"
    );
    #[cfg(windows)]
    let (hooks, keep) = hooks_path()?;
    #[cfg(not(windows))]
    let (hooks, keep): (String, Keep) = ("/dev/null".to_owned(), None);
    let mut config = vec![("core.hooksPath".to_owned(), hooks)];
    config.extend(pairs(&HARDENED_CONFIG));
    let quiet = pairs(&NON_INTERACTIVE_ENV);
    let reads: Vec<(String, String)> = config
        .iter()
        .filter(|(key, _)| !key.starts_with("filter."))
        .cloned()
        .collect();
    let user = GitRunner::from_profile(&reads, &quiet, keep.clone());
    config.extend(user_content_settings(&user, cwd)?);

    let mut env_pairs = pairs(&HARDENED_ENV);
    let base = GitRunner::from_profile(&config, &env_pairs, keep.clone());
    let drivers = filter_drivers(&base, cwd)?;
    let mut count = 0usize;
    for driver in &drivers {
        for (var, value) in FILTER_BLANKS {
            env_pairs.push((
                format!("GIT_CONFIG_KEY_{count}"),
                format!("filter.{driver}.{var}"),
            ));
            env_pairs.push((format!("GIT_CONFIG_VALUE_{count}"), value.to_owned()));
            count += 1;
        }
    }
    if count > 0 {
        env_pairs.push(("GIT_CONFIG_COUNT".to_owned(), count.to_string()));
    }
    env_pairs.extend(extra_env.iter().cloned());

    let mut validation = config.clone();
    validation.extend(pairs(&VALIDATION_CONFIG));
    Ok(Hardened {
        run: GitRunner::from_profile(&config, &env_pairs, keep.clone()),
        validate: GitRunner::from_profile(&validation, &env_pairs, keep),
        user,
    })
}

fn config_records(bytes: &[u8]) -> Result<Vec<(String, Option<String>)>, HandoffError> {
    orbist_trace::skip!("Pure parser of git config records; the values are not traced");
    let bad = || HandoffError::new(HandoffRefusal::InvalidHandoff, "Non-UTF-8 git setting.");
    bytes
        .split(|b| *b == 0)
        .filter(|r| !r.is_empty())
        .map(|record| {
            let text = std::str::from_utf8(record).map_err(|_| bad())?;
            Ok(match text.split_once('\n') {
                Some((key, value)) => (key.to_owned(), Some(value.to_owned())),
                None => (text.to_owned(), None),
            })
        })
        .collect()
}

fn get_regexp(
    git: &GitRunner,
    cwd: &Path,
    args: &[&str],
) -> Result<Vec<(String, Option<String>)>, HandoffError> {
    orbist_trace::skip!("Reads git configuration; the values are not traced");
    let mut all = vec!["config", "-z"];
    all.extend(args);
    let out = git.run(
        cwd,
        &all,
        &GitOptions {
            allow_non_zero_exit: true,
            ..Default::default()
        },
    )?;
    match out.exit_code {
        Some(0) => config_records(&out.stdout_bytes),
        Some(1) => Ok(Vec::new()),
        _ => Err(HandoffError::new(
            HandoffRefusal::InvalidHandoff,
            format!("Cannot read git settings: {}", out.stderr.trim()),
        )),
    }
}

fn user_content_settings(
    user: &GitRunner,
    cwd: &Path,
) -> Result<Vec<(String, String)>, HandoffError> {
    orbist_trace::skip!("Reads user content filter settings; the paths and values are not traced");
    let mut effective: Vec<(String, String)> = Vec::new();
    for (key, value) in get_regexp(
        user,
        cwd,
        &["--type=path", "--get-regexp", USER_CONTENT_SETTINGS],
    )? {
        let Some(value) = value.filter(|v| !v.is_empty() && !v.contains(['\n', '\r'])) else {
            continue;
        };
        if USER_PATH_SETTINGS.contains(&key.as_str()) && !Path::new(&value).is_absolute() {
            continue;
        }
        effective.retain(|(k, _)| *k != key);
        effective.push((key, value));
    }
    Ok(effective)
}

fn filter_drivers(git: &GitRunner, cwd: &Path) -> Result<Vec<String>, HandoffError> {
    orbist_trace::skip!("Reads filter driver names from git configuration");
    let mut drivers: Vec<String> = Vec::new();
    for (key, _) in get_regexp(git, cwd, &["--get-regexp", r"^filter\."])? {
        if let Some((driver, _)) = key
            .strip_prefix("filter.")
            .and_then(|rest| rest.rsplit_once('.'))
            && !drivers.iter().any(|d| d == driver)
        {
            drivers.push(driver.to_owned());
        }
    }
    if drivers.len() > MAX_FILTER_DRIVERS {
        return Err(HandoffError::new(
            HandoffRefusal::InvalidHandoff,
            "The repository configures too many filter drivers.",
        ));
    }
    Ok(drivers)
}

pub fn user_filter_drivers(user: &GitRunner, cwd: &Path) -> Result<Vec<String>, HandoffError> {
    orbist_trace::skip!("Reads user filter driver names from git configuration");
    let mut commands: Vec<(String, bool)> = Vec::new();
    for (key, value) in get_regexp(
        user,
        cwd,
        &["--get-regexp", r"^filter\..*\.(clean|smudge|process)$"],
    )? {
        let set = value.is_some_and(|v| !v.is_empty());
        commands.retain(|(k, _)| *k != key);
        commands.push((key, set));
    }
    let mut drivers: Vec<String> = Vec::new();
    for (key, set) in commands {
        if let Some((driver, _)) = key
            .strip_prefix("filter.")
            .and_then(|rest| rest.rsplit_once('.'))
            && set
            && !drivers.iter().any(|d| d == driver)
        {
            drivers.push(driver.to_owned());
        }
    }
    Ok(drivers)
}

pub fn refuse_includes_inside(
    git: &GitRunner,
    cwd: &Path,
    target: &Path,
) -> Result<(), HandoffError> {
    orbist_trace::skip!("Validation whose refusal is returned and recorded by the handoff caller");
    let target = resolve_existing(target);
    let out = git.run(
        cwd,
        &[
            "config",
            "-z",
            "--show-origin",
            "--get-regexp",
            r"^include(if\..*)?\.path$",
        ],
        &GitOptions {
            allow_non_zero_exit: true,
            ..Default::default()
        },
    )?;
    if out.exit_code == Some(1) {
        return Ok(());
    }
    if !out.success() {
        return Err(HandoffError::new(
            HandoffRefusal::InvalidHandoff,
            "Cannot read the repository's includes.",
        ));
    }
    let tokens: Vec<&[u8]> = out.stdout_bytes.split(|b| *b == 0).collect();
    for pair in tokens.chunks(2) {
        let [origin, record] = pair else { continue };
        let (Ok(origin), Ok(record)) = (std::str::from_utf8(origin), std::str::from_utf8(record))
        else {
            return Err(HandoffError::new(
                HandoffRefusal::InvalidHandoff,
                "Non-UTF-8 include.",
            ));
        };
        let Some(file) = origin.strip_prefix("file:") else {
            continue;
        };
        let Some((_, value)) = record.split_once('\n') else {
            continue;
        };
        let value = match value.strip_prefix("~/") {
            Some(rest) => env::var_os("HOME")
                .map_or_else(|| PathBuf::from(value), |h| PathBuf::from(h).join(rest)),
            None => PathBuf::from(value),
        };
        let config_dir = cwd
            .join(file)
            .parent()
            .map_or_else(PathBuf::new, Path::to_path_buf);
        let included = resolve_existing(&config_dir.join(value));
        if included.starts_with(&target) {
            return Err(HandoffError::new(
                HandoffRefusal::InvalidHandoff,
                format!(
                    "The repository's git settings include {}, inside the checkout the handoff writes.",
                    included.display()
                ),
            ));
        }
    }
    Ok(())
}

fn resolve_existing(path: &Path) -> PathBuf {
    orbist_trace::skip!("Pure path resolution against existing parents");
    let mut lexical = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                lexical.pop();
            }
            Component::CurDir => {}
            other => lexical.push(other),
        }
    }
    let mut tail = Vec::new();
    let mut head = lexical.as_path();
    loop {
        if let Ok(real) = fs::canonicalize(head) {
            let mut out = real;
            for part in tail.iter().rev() {
                out.push(part);
            }
            return out;
        }
        match (head.parent(), head.file_name()) {
            (Some(parent), Some(name)) => {
                tail.push(name.to_owned());
                head = parent;
            }
            _ => return lexical,
        }
    }
}
