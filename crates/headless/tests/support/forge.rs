use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process, thread,
    time::Duration,
};

fn beside(suffix: &str) -> PathBuf {
    env::current_exe().unwrap().with_extension(suffix)
}

fn hosts(config: Option<&Path>) -> PathBuf {
    config.map_or_else(|| beside("host"), |config| config.join("hosts.yml"))
}

fn main() {
    let args = env::args().skip(1).collect::<Vec<_>>().join(" ");
    let config = env::var_os("GH_CONFIG_DIR")
        .filter(|value| value.to_str() != option_env!("GH_CONFIG_DIR"))
        .map(PathBuf::from);
    let mut log = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(beside("log"))
        .unwrap();
    let line = format!(
        "{args}\t{}\n",
        config
            .as_deref()
            .map_or_else(|| "-".to_owned(), |path| path.display().to_string())
    );
    log.write_all(line.as_bytes()).unwrap();
    drop(log);
    if args == "--version" {
        println!("gh version 9.9.9");
        return;
    }
    let hosts = hosts(config.as_deref());
    match args.as_str() {
        "auth status --hostname github.com" => {
            #[cfg(unix)]
            if config.is_none() {
                use std::os::{fd::AsFd, unix::fs::FileTypeExt};
                let output =
                    fs::File::from(std::io::stdout().as_fd().try_clone_to_owned().unwrap());
                if output.metadata().unwrap().file_type().is_fifo() {
                    fs::write(beside("status-piped"), "").unwrap();
                }
            }
            process::exit(i32::from(!hosts.exists()));
        }
        "api user --jq .login" => match fs::read_to_string(&hosts) {
            Ok(user) => println!("{}", user.trim()),
            Err(_) => process::exit(1),
        },
        "auth logout --hostname github.com" => {
            fs::remove_file(&hosts).ok();
        }
        "auth login --hostname github.com --git-protocol https --web --clipboard=false --insecure-storage" =>
        {
            let config = config.expect("a private config folder");
            let no_browser = env::var_os("GH_BROWSER").is_some_and(|value| !value.is_empty())
                || env::var_os("BROWSER").is_some_and(|value| !value.is_empty());
            if !no_browser {
                fs::write(config.join("cli-opened-browser"), "opened\n").unwrap();
            }
            eprintln!("! First copy your one-time code: 21A2-11BE");
            eprintln!(
                "Open this URL to continue in your web browser: https://github.com.evil.example/login/device"
            );
            eprintln!(
                "Open this URL to continue in your web browser: https://github.com/login/device"
            );
            if beside("hang").exists() {
                fs::write(config.join("pid"), process::id().to_string()).unwrap();
                thread::sleep(Duration::from_secs(600));
            }
            thread::sleep(Duration::from_millis(500));
            if beside("fail").exists() {
                eprintln!("failed to authenticate via web browser: access_denied");
                process::exit(1);
            }
            let vars = env::vars()
                .map(|(key, value)| format!("{key}={value}\n"))
                .collect::<String>();
            fs::write(config.join("env.txt"), vars).unwrap();
            fs::write(hosts, "octocat\n").unwrap();
        }
        _ => process::exit(2),
    }
}
