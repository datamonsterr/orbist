use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::Path;
use std::process::Command;

use serde::Deserialize;

const DESIGN: &str = "design/gpui-redesign";
const FONTS: [(&str, &str, u16); 5] = [
    ("Space Grotesk", "SpaceGrotesk-Light.ttf", 300),
    ("Space Grotesk", "SpaceGrotesk-Regular.ttf", 400),
    ("Space Grotesk", "SpaceGrotesk-Medium.ttf", 500),
    ("JetBrains Mono", "JetBrainsMono-Regular.ttf", 400),
    ("JetBrains Mono", "JetBrainsMono-Medium.ttf", 500),
];

#[derive(Deserialize)]
struct Manifest {
    state: Vec<VisualState>,
}

#[derive(Deserialize)]
struct VisualState {
    name: String,
    width: u32,
    height: u32,
    board: Vec<Board>,
}

#[derive(Deserialize)]
struct Board {
    file: String,
    width: u32,
    height: u32,
    #[serde(default)]
    props: toml::Table,
    #[serde(default)]
    state: toml::Table,
}

fn select(mut states: Vec<VisualState>, names: &[OsString]) -> Result<Vec<VisualState>, String> {
    if names.is_empty() {
        return Ok(states);
    }
    for name in names {
        if !states.iter().any(|state| name == OsStr::new(&state.name)) {
            let available = states
                .iter()
                .map(|state| state.name.as_str())
                .collect::<Vec<_>>();
            return Err(format!(
                "Unknown snapshot state {}. Available states: {}",
                name.display(),
                available.join(", ")
            ));
        }
    }
    states.retain(|state| names.iter().any(|name| name == OsStr::new(&state.name)));
    Ok(states)
}

pub(super) fn capture(root: &Path, names: &[OsString]) -> Result<bool, String> {
    let manifest = root.join(DESIGN).join("visual-states.toml");
    let manifest: Manifest = toml::from_str(&super::read_text(&manifest)?)
        .map_err(|error| format!("visual-states.toml: {error}"))?;
    let states = select(manifest.state, names)?;
    let output = root.join("target/visual");
    let work = output.join("work");
    fs::create_dir_all(&work).map_err(|error| format!("{}: {error}", work.display()))?;
    copy(
        &root.join(DESIGN).join("visual-support.js"),
        &work.join("support.js"),
    )?;
    build(root)?;
    let binary = root.join("target/debug/orbist");
    for state in &states {
        let app = output.join(format!("{}.png", state.name));
        run(Command::new(&binary)
            .arg("--snapshot")
            .arg(&state.name)
            .arg(&app)
            .arg(state.width.to_string())
            .arg(state.height.to_string()))?;
        println!("{}", app.display());
        for (index, board) in state.board.iter().enumerate() {
            let suffix = if index == 0 {
                String::new()
            } else {
                format!("-{}", index + 1)
            };
            let reference = output.join(format!("{}.reference{suffix}.png", state.name));
            render(root, &work, board, &reference)?;
            println!("{}", reference.display());
        }
    }
    Ok(true)
}

fn build(root: &Path) -> Result<(), String> {
    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    run(Command::new(cargo)
        .current_dir(root)
        .args(["build", "--locked", "--package", "orbist-desktop"])
        .args(["--features", "snapshot", "--target-dir", "target"]))
}

fn run(command: &mut Command) -> Result<(), String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let status = command
        .status()
        .map_err(|error| format!("Cannot run {program}: {error}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{program} failed with {status}"))
    }
}

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    fs::copy(from, to)
        .map(|_| ())
        .map_err(|error| format!("{}: {error}", from.display()))
}

fn font_faces(root: &Path) -> String {
    let fonts = root.join("crates/desktop/assets/fonts");
    let faces = FONTS.map(|(family, file, weight)| {
        format!(
            "@font-face{{font-family:'{family}';font-weight:{weight};src:url('file://{}')}}",
            fonts.join(file).display()
        )
    });
    let faces = faces.concat();
    format!("<style>{faces}</style>")
}

fn json(value: &toml::Value) -> String {
    match value {
        toml::Value::String(text) => format!("{text:?}"),
        toml::Value::Table(table) => object(table),
        toml::Value::Array(items) => {
            let items: Vec<_> = items.iter().map(json).collect();
            format!("[{}]", items.join(","))
        }
        other => other.to_string(),
    }
}

fn object(table: &toml::Table) -> String {
    let fields: Vec<_> = table
        .iter()
        .map(|(name, value)| format!("{name:?}:{}", json(value)))
        .collect();
    format!("{{{}}}", fields.join(","))
}

fn prepare(root: &Path, board: &Board) -> Result<String, String> {
    let source = super::read_text(&root.join(DESIGN).join("canvas").join(&board.file))?;
    let local: Vec<_> = source
        .lines()
        .filter(|line| !line.contains("fonts.googleapis.com"))
        .collect();
    let overrides = format!(
        "{}<script>window.orbistOverrides={{props:{},state:{}}}</script>\n<script src=\"./support.js\">",
        font_faces(root),
        object(&board.props),
        object(&board.state),
    );
    Ok(local
        .join("\n")
        .replacen("<script src=\"./support.js\">", &overrides, 1))
}

fn render(root: &Path, work: &Path, board: &Board, output: &Path) -> Result<(), String> {
    let page = work.join(&board.file);
    fs::write(&page, prepare(root, board)?)
        .map_err(|error| format!("{}: {error}", page.display()))?;
    let browser = env::var_os("CHROMIUM").unwrap_or_else(|| "chromium".into());
    run(Command::new(browser)
        .args([
            "--headless",
            "--disable-gpu",
            "--hide-scrollbars",
            "--force-device-scale-factor=2",
            "--force-prefers-reduced-motion",
            "--allow-file-access-from-files",
            "--virtual-time-budget=4000",
            "--log-level=3",
        ])
        .arg(format!(
            "--user-data-dir={}",
            work.join("profile").display()
        ))
        .arg(format!("--window-size={},{}", board.width, board.height))
        .arg(format!("--screenshot={}", output.display()))
        .arg(format!("file://{}", page.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selected(names: &[&str]) -> Result<Vec<String>, String> {
        let states = ["one", "two", "three"].map(|name| VisualState {
            name: name.to_owned(),
            width: 1,
            height: 1,
            board: Vec::new(),
        });
        let names = names.iter().map(OsString::from).collect::<Vec<_>>();
        Ok(select(states.into(), &names)?
            .into_iter()
            .map(|state| state.name)
            .collect())
    }

    #[test]
    fn defaults_to_full_manifest() -> Result<(), String> {
        assert_eq!(selected(&[])?, ["one", "two", "three"]);
        Ok(())
    }

    #[test]
    fn captures_requested_states_once_in_manifest_order() -> Result<(), String> {
        assert_eq!(selected(&["three", "one", "three"])?, ["one", "three"]);
        Ok(())
    }

    #[test]
    fn rejects_unknown_state_after_valid_name() {
        assert!(
            selected(&["one", "missing"])
                .is_err_and(|error| error.contains("missing") && error.contains("two"))
        );
    }
}
