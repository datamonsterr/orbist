#![cfg(test)]

use super::*;
use rustix::process::{Pid, Signal, kill_process};
use std::process::Stdio;
use tokio::{
    io::{AsyncBufReadExt, BufReader, Lines},
    process::{Child, ChildStdout, Command},
};

const PLAN: &str = "ORBIST_TEST_SLEEPER_PLAN";
const NAME: &str = "remote::tests::sleep::a_suspended_computer_probes_its_current_path_on_wake";
const HOUR_MS: u64 = 3_600_000;

#[derive(Serialize, Deserialize)]
struct Plan {
    address: SocketAddr,
    home_pin: String,
    certificate: Vec<u8>,
    secret: Vec<u8>,
    skew: PathBuf,
}

async fn sleeper(plan: &Path) -> TestResult {
    let plan: Plan = serde_json::from_slice(&fs::read(plan)?)?;
    let key = DeviceKey::from_der(plan.certificate, plan.secret);
    let home = keyed(&plan.home_pin, "home");
    let roster = Roster::default();
    roster.trust(plan.home_pin.clone(), home.clone());
    let transport = Arc::new(
        KeyedTransport::bind(
            Way::new(None)?,
            keyed(&key.fingerprint()?, "desktop"),
            key,
            roster,
            SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        )
        .await?,
    );
    let client = Arc::new(RemoteClient::connect_with(
        transport,
        home,
        RouteTarget::new(vec![plan.address]),
        fast_race(),
    ));
    let skew = plan.skew;
    let timing = WatchTiming {
        wake_check: Duration::from_millis(20),
        config_check: Duration::from_secs(3_600),
        upgrade_interval: || DIRECT_UPGRADE_INTERVAL,
        wall_ms: Arc::new(move || {
            now_ms()
                + fs::read_to_string(&skew)
                    .ok()
                    .and_then(|ms| ms.trim().parse::<u64>().ok())
                    .unwrap_or(0)
        }),
    };
    let routes = tempfile::tempdir()?;
    let (views, mut seen) = watch::channel(test_view("start"));
    tokio::spawn(WatchLoop::new(client, routes.path().to_path_buf(), views, timing).run());
    loop {
        seen.changed().await?;
        let marker = view_marker(&seen.borrow_and_update())
            .unwrap_or_default()
            .to_owned();
        orbist_trace::out!("view {marker}");
    }
}

fn signal(child: &Child, signal: Signal) -> TestResult {
    let pid = child
        .id()
        .and_then(|id| Pid::from_raw(i32::try_from(id).ok()?))
        .ok_or("the computer process is gone")?;
    kill_process(pid, signal)?;
    Ok(())
}

fn suspended(child: &Child) -> TestResult<bool> {
    let pid = child.id().ok_or("the computer process is gone")?;
    let state = std::process::Command::new("ps")
        .args(["-o", "state=", "-p", &pid.to_string()])
        .output()?;
    Ok(String::from_utf8_lossy(&state.stdout)
        .trim_start()
        .starts_with('T'))
}

async fn suspend(child: &Child, skew: &Path, jump_ms: u64) -> TestResult {
    signal(child, Signal::STOP)?;
    tokio::time::timeout(Duration::from_secs(5), async {
        while !suspended(child)? {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        TestResult::Ok(())
    })
    .await??;
    fs::write(skew, jump_ms.to_string())?;
    Ok(())
}

async fn shows(lines: &mut Lines<BufReader<ChildStdout>>, marker: &str) -> TestResult {
    let wanted = format!("view {marker}");
    tokio::time::timeout(Duration::from_secs(20), async {
        while let Some(line) = lines.next_line().await? {
            if line.ends_with(&wanted) {
                return TestResult::Ok(());
            }
        }
        Err(format!("the computer exited before showing {marker}").into())
    })
    .await?
}

async fn incoming_watch(incoming: &mut mpsc::UnboundedReceiver<HomeLine>) -> TestResult<HomeLine> {
    let (line, request) = tokio::time::timeout(Duration::from_secs(20), async {
        let mut line = incoming.recv().await.ok_or("no incoming connection")?;
        let request: LocalRequest = receive(&mut line).await?;
        TestResult::Ok((line, request))
    })
    .await??;
    assert_eq!(request, LocalRequest::Watch);
    Ok(line)
}

async fn no_reopen(incoming: &mut mpsc::UnboundedReceiver<HomeLine>, wait: Duration) {
    assert!(
        tokio::time::timeout(wait, incoming.recv()).await.is_err(),
        "the computer opened another watch connection"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_suspended_computer_probes_its_current_path_on_wake() -> TestResult {
    if let Some(plan) = std::env::var_os(PLAN) {
        return sleeper(Path::new(&plan)).await;
    }
    let key = DeviceKey::generate()?;
    let (home, mut incoming) = scripted_home_for(key.clone()).await?;
    let dir = tempfile::tempdir()?;
    let skew = dir.path().join("skew");
    fs::write(&skew, "0")?;
    let plan = dir.path().join("plan.json");
    fs::write(
        &plan,
        serde_json::to_vec(&Plan {
            address: home.direct_addr,
            home_pin: home.home_identity.node_key.0.clone(),
            certificate: key.certificate().to_vec(),
            secret: key.secret().to_vec(),
            skew: skew.clone(),
        })?,
    )?;
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--exact", NAME, "--nocapture", "--test-threads=1"])
        .env(PLAN, &plan)
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()?;
    let mut lines = BufReader::new(child.stdout.take().ok_or("no output")?).lines();

    let mut line = incoming_watch(&mut incoming).await?;
    send(&mut line, &LocalReply::View(Box::new(test_view("working")))).await?;
    shows(&mut lines, "working").await?;

    for round in 1..=3 {
        suspend(&child, &skew, round * HOUR_MS).await?;
        let progress = format!("progress-{round}");
        send(&mut line, &LocalReply::View(Box::new(test_view(&progress)))).await?;
        tokio::time::sleep(Duration::from_millis(200)).await;
        signal(&child, Signal::CONT)?;
        let ping = tokio::time::timeout(Duration::from_secs(10), receive::<WatchPing>(&mut line))
            .await??;
        send(&mut line, &ping.heartbeat()).await?;
        shows(&mut lines, &progress).await?;
        no_reopen(&mut incoming, Duration::from_millis(300)).await;
    }
    no_reopen(&mut incoming, Duration::from_secs(2)).await;
    assert_eq!(
        home.connections.load(Ordering::SeqCst),
        1,
        "one retry owner kept the one path through every wake"
    );

    suspend(&child, &skew, 4 * HOUR_MS).await?;
    signal(&child, Signal::CONT)?;
    let _unanswered: WatchPing =
        tokio::time::timeout(Duration::from_secs(10), receive(&mut line)).await??;
    let mut replaced = incoming_watch(&mut incoming).await?;
    send(
        &mut replaced,
        &LocalReply::View(Box::new(test_view("replaced"))),
    )
    .await?;
    shows(&mut lines, "replaced").await?;
    no_reopen(&mut incoming, Duration::from_secs(2)).await;
    assert_eq!(home.connections.load(Ordering::SeqCst), 2);
    drop(line);
    child.kill().await?;
    Ok(())
}
