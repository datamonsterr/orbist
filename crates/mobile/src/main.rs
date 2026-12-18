#[cfg(not(unix))]
fn main() {
    orbist_trace::skip!("Simulator entry point without a session");
    orbist_trace::err!("Orbist mobile host requires Unix private file permissions.");
    std::process::exit(1);
}

#[cfg(unix)]
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    use anyhow::Context;
    use orbist_mobile::{Host, write_private};
    use std::{env, io::Write, path::PathBuf};
    use tokio::io::{AsyncBufReadExt, BufReader};

    const HELP: &str = "orbist-mobile [--bind 127.0.0.1:8443] [--state DIR] [--link-file FILE]
Use a private state directory (default ~/.orbist-mobile). Bind a specific private LAN or
overlay address to allow other devices. Port 0 chooses a free port. For Android emulator
loopback run adb reverse tcp:PORT tcp:PORT with the printed port.
--link-file writes one invitation at startup to a new 0600 file instead of displaying QR.
Commands:
  pair            show one QR for five minutes, replacing any earlier invitation
  reply TEXT      answer the latest message
  note TEXT       send an annotatable note
  question TEXT   ask a Yes/No question
  history         show saved messages, cards and responses
  list            show paired phones
  remove ID       revoke a phone and disconnect it
  help / quit
Scan only on your own phone and confirm the address there. All paired phones share
the conversation and board. Keep invitations, history and terminal output private.";
    orbist_trace::skip!("Simulator entry point without a session");
    let mut args = env::args().skip(1);
    let mut addr = "127.0.0.1:8443".parse()?;
    let mut dir = None;
    let mut invitation = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                orbist_trace::out!("{HELP}");
                return Ok(());
            }
            "--bind" => addr = args.next().context("missing address")?.parse()?,
            "--state" => dir = Some(PathBuf::from(args.next().context("missing directory")?)),
            "--link-file" => invitation = Some(PathBuf::from(args.next().context("missing file")?)),
            _ => anyhow::bail!("unknown option, see --help"),
        }
    }
    let dir = dir
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".orbist-mobile")))
        .context("use --state DIR")?;
    let (host, listener) = Host::bind(&dir, addr).await?;
    let mut events = host.events()?;
    if let Some(file) = invitation {
        write_private(&file, host.invite()?.as_bytes())?;
    }
    orbist_trace::out!("listening {}", listener.local_addr()?);
    let serve = host.clone().serve(listener);
    tokio::pin!(serve);
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    loop {
        std::io::stdout().flush()?;
        tokio::select! {
            result = &mut serve => return result,
            event = events.recv() => if let Ok(v) = event {
                display(&v);
            } else {
                orbist_trace::err!("Missed updates. Use history and list.");
            },
            line = lines.next_line() => {
                let Some(line) = line? else { break };
                match line.trim() {
                    "quit" => break,
                    "help" => orbist_trace::out!("{HELP}"),
                    "pair" => if let Err(e) = show_qr(&host) { orbist_trace::err!("{e}") },
                    "" => {},
                    cmd => match host.command(cmd) {
                        Ok(v) => display(&v),
                        Err(e) => orbist_trace::err!("{e}")
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn show_qr(host: &orbist_mobile::Host) -> anyhow::Result<()> {
    use std::io::IsTerminal;
    orbist_trace::skip!("Pairing codes are private");
    anyhow::ensure!(
        std::io::stdout().is_terminal(),
        "QR requires a terminal, use --link-file"
    );
    let qr = qrcodegen::QrCode::encode_text(&host.invite()?, qrcodegen::QrCodeEcc::Medium)?;
    for y in (-4..qr.size() + 4).step_by(2) {
        let mut row = String::new();
        for x in -4..qr.size() + 4 {
            row.push(match (qr.get_module(x, y), qr.get_module(x, y + 1)) {
                (true, true) => ' ',
                (true, false) => '▄',
                (false, true) => '▀',
                (false, false) => '█',
            });
        }
        orbist_trace::out!("\x1b[97;40m{row}\x1b[0m");
    }
    orbist_trace::out!("Scan and confirm on phone within five minutes.");
    Ok(())
}

#[cfg(unix)]
fn display(value: &serde_json::Value) {
    orbist_trace::skip!("Simulator console output");
    let text = value.to_string();
    orbist_trace::out!(
        "{}",
        text.chars()
            .filter(
                |c| !c.is_control() && !matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            )
            .collect::<String>()
    );
}
