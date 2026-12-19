use std::{env, fs, io, path::PathBuf, process, thread, time::Duration};

fn main() {
    let args = env::args().skip(1).collect::<Vec<_>>().join(" ");
    if args == "--version" {
        println!("9.9.9");
        return;
    }
    let home = PathBuf::from(env::var_os("HOME").unwrap());
    let ok = home.join("ok");
    let no_browser = env::var_os("BROWSER").is_some_and(|value| !value.is_empty());
    match args.as_str() {
        "auth status --json" => {
            println!("{{\"loggedIn\":{}}}", ok.exists());
            return;
        }
        "login status" => process::exit(i32::from(!ok.exists())),
        "auth login --claudeai" => {
            if !no_browser {
                fs::write(home.join("cli-opened-browser"), "opened\n").unwrap();
            }
            if env::current_exe().unwrap().with_extension("skip").exists() {
                return;
            }
            println!("Opening browser to sign in");
            println!(
                "\x1b]8;;https://claude.ai.evil.example/steal\x07https://claude.ai.evil.example/steal\x1b]8;;\x07"
            );
            if env::current_exe().unwrap().with_extension("nolink").exists() {
                println!("If the browser did not open, visit the link printed by a newer CLI");
            } else {
                let token = "eyJyZXNwb25zZV90eXBlIjoiY29kZSIsImNsaWVudF9pZCI6IjllMWYtMDAwMCIsInNjb3BlIjoib3JnOmNyZWF0ZV9hcGlfa2V5IHVzZXI6cHJvZmlsZSIsInN0YXRlIjoiYWJjZGVmIn0";
                println!(
                    "\x1b]8;;https://claude.ai/oauth/authorize?{token}\x07https://claude.ai/oauth/authorize?{token}\x1b]8;;\x07"
                );
            }
            eprint!("Paste code here if prompted > ");
            let mut code = String::new();
            io::stdin().read_line(&mut code).unwrap();
            if code.trim_end() != "good" {
                eprintln!("OAuth error: Invalid code");
                process::exit(1);
            }
        }
        "login --device-auth" => {
            eprintln!("access_token=planted-private-token");
            if !no_browser {
                fs::write(home.join("cli-opened-browser"), "opened\n").unwrap();
            }
            println!("Open https://auth.openai.com/codex/device in your browser");
            println!("and enter this one-time code: WXYZ-7K2Q");
            thread::sleep(Duration::from_secs(1));
        }
        "login" => {
            if !no_browser {
                fs::write(home.join("cli-opened-browser"), "opened\n").unwrap();
            }
            fs::write(home.join("pid"), process::id().to_string()).unwrap();
            println!("Starting local login server on http://localhost:1455");
            println!("https://auth.openai.com/oauth/authorize?response_type=code");
            thread::sleep(Duration::from_secs(600));
        }
        _ => process::exit(2),
    }
    let vars = env::vars()
        .map(|(key, value)| format!("{key}={value}\n"))
        .collect::<String>();
    fs::write(home.join("env.txt"), vars).unwrap();
    fs::write(ok, "").unwrap();
}
