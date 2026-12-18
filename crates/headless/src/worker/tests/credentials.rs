use super::{
    AttemptState, Device, DeviceKey, Error, MemoryTransport, Order, Path, PathBuf, Profile,
    Programs, Role, Status, Store, TestFleet, TestResult, Timestamp, Worker, address, attempt,
    configure, exchange, fs, identity, init_git_repo, receive_batch, wait_for_event,
    write_executable,
};
use orbist_protocol::{Message, NodeKey, PairingOffer, workload::Batch};
use std::{process::Stdio, time::Duration};

const DESK: &str = "sk-orbist-canary-desk-5f1c09";
const LAPTOP: &str = "sk-orbist-canary-laptop-a83e";
const LEGACY: &str = "sk-orbist-canary-legacy-77d2";
const REFERENCE: &str = "system-codex";

fn provider(token: &Path, launches: &Path) -> String {
    format!(
        "#!/bin/sh\n\
if [ \"$1\" = \"--version\" ]; then\n\
  echo \"codex 0.142.0\"\n\
  exit 0\n\
fi\n\
[ -s \"{token}\" ] || exit 7\n\
echo launch >> \"{launches}\"\n\
read -r _line1\n\
echo '{{\"id\":1,\"result\":{{}}}}'\n\
read -r _line2\n\
read -r _line3\n\
echo '{{\"id\":2,\"result\":{{\"thread\":{{\"id\":\"thread-signed-in\"}}}}}}'\n\
read -r _line4\n\
echo '{{\"id\":3,\"result\":{{}}}}'\n\
/usr/bin/cksum < \"{token}\" | /usr/bin/cut -d' ' -f1 > provider-proof.txt\n\
echo '{{\"method\":\"item/agentMessage/delta\",\"params\":{{\"delta\":\"signed in\"}}}}'\n\
echo '{{\"method\":\"turn/completed\",\"params\":{{\"turn\":{{\"status\":\"completed\"}}}}}}'\n",
        token = token.display(),
        launches = launches.display(),
    )
}

fn checksum(token: &Path) -> Result<String, Box<dyn Error>> {
    let output = std::process::Command::new("sh")
        .args(["-c", "cksum | cut -d' ' -f1"])
        .stdin(Stdio::from(fs::File::open(token)?))
        .output()?;
    Ok(String::from_utf8(output.stdout)?)
}

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle.as_bytes())
}

fn files(dir: &Path, found: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            files(&path, found)?;
        } else {
            found.push(path);
        }
    }
    Ok(())
}

struct Member {
    node: NodeKey,
    key: u8,
    offer: PairingOffer,
    transport: MemoryTransport,
    device: Device,
    worker: Worker,
    programs: Programs,
    state: PathBuf,
    ledger: PathBuf,
    token: PathBuf,
    launches: PathBuf,
    profile: Profile,
    wire: Vec<u8>,
}

impl Member {
    async fn join(
        fleet: &mut TestFleet,
        root: &Path,
        name: &str,
        key: u8,
        canary: Option<&str>,
    ) -> Result<Self, Box<dyn Error>> {
        let dir = root.join(name);
        let repo = dir.join("repo");
        let profile = Profile {
            project: 5,
            repository: init_git_repo(&repo)?,
            revision: 1,
            driver: "codex".to_owned(),
            account: REFERENCE.to_owned(),
            grants: vec!["read".to_owned()],
        };
        let token = dir.join("provider").join("token");
        fs::create_dir_all(dir.join("provider"))?;
        if let Some(canary) = canary {
            fs::write(&token, canary)?;
        }
        let launches = dir.join("launches");
        let bin = dir.join("bin");
        write_executable(&bin, "codex", &provider(&token, &launches))?;
        let programs = Programs::confined(bin.as_os_str(), root);
        let state = dir.join("worker");
        if canary.is_some() {
            configure(&state, &repo, &profile)?;
        }
        let node = identity(name).node_key;
        let transport = fleet.network.bind(identity(name), address(key));
        let offer = fleet
            .coordinator
            .issue_offer(name, Role::Worker, Timestamp(1000))?;
        let ledger = dir.join("ledger.redb");
        let device = Self::enroll(fleet, &transport, key, &offer, &ledger).await?;
        let worker = Worker::open(&state, &programs, &node)?;
        Ok(Self {
            node,
            key,
            offer,
            transport,
            device,
            worker,
            programs,
            state,
            ledger,
            token,
            launches,
            profile,
            wire: Vec::new(),
        })
    }

    async fn enroll(
        fleet: &mut TestFleet,
        transport: &MemoryTransport,
        key: u8,
        offer: &PairingOffer,
        ledger: &Path,
    ) -> Result<Device, Box<dyn Error>> {
        let mut device = Device::persistent(
            DeviceKey::from_secret(&[key; 32]),
            Role::Worker,
            Store::open(ledger)?,
        )?;
        device.accept_offer(offer.clone());
        exchange(
            &mut fleet.coordinator,
            &fleet.home,
            &mut device,
            transport,
            Timestamp(1),
        )
        .await?;
        Ok(device)
    }

    async fn restart(mut self, fleet: &mut TestFleet) -> Result<Self, Box<dyn Error>> {
        drop(self.worker);
        let placeholder = Device::persistent(
            DeviceKey::from_secret(&[0; 32]),
            Role::Worker,
            Store::open(&self.ledger.with_extension("closed"))?,
        )?;
        drop(std::mem::replace(&mut self.device, placeholder));
        self.device =
            Self::enroll(fleet, &self.transport, self.key, &self.offer, &self.ledger).await?;
        self.worker = Worker::open(&self.state, &self.programs, &self.node)?;
        Ok(self)
    }

    async fn sync(&mut self, fleet: &mut TestFleet, now_ms: u64) -> TestResult {
        use orbist_net::Transport as _;
        let poll = self.worker.poll(&mut self.device, now_ms)?;
        self.wire
            .extend(serde_json::to_vec(&Message::WorkPoll(Box::new(
                poll.clone(),
            )))?);
        let coordinator = &mut fleet.coordinator;
        let home = &fleet.home;
        let serve_home = async {
            let mut connection = home.accept().await?;
            match orbist_fleet::serve(coordinator, &mut connection, Timestamp(now_ms)).await {
                Ok(()) | Err(orbist_fleet::SessionError::Net(orbist_net::NetError::Closed)) => {
                    Ok(())
                }
                Err(error) => Err(Box::<dyn Error>::from(error)),
            }
        };
        let device = &mut self.device;
        let transport = &self.transport;
        let sync_worker = async {
            Ok::<Option<Batch>, Box<dyn Error>>(device.sync_work(transport, Some(&poll)).await?)
        };
        let ((), batch) = tokio::try_join!(serve_home, sync_worker)?;
        if let Some(batch) = batch {
            self.wire
                .extend(serde_json::to_vec(&Message::WorkBatch(Box::new(
                    batch.clone(),
                )))?);
            self.worker.receive(&mut self.device, batch)?;
        }
        Ok(())
    }

    fn order(&self, run: &str, profile: Profile) -> Order {
        Order {
            attempt: attempt("ORB-J05", run),
            origin: "first-mate".to_owned(),
            worker: self.node.clone(),
            profile,
            prompt: "use the signed-in provider".to_owned(),
            instructions: Vec::new(),
            limits: None,
            handoff: None,
        }
    }

    async fn run(
        &mut self,
        fleet: &mut TestFleet,
        run: &str,
        now_ms: u64,
    ) -> Result<String, Box<dyn Error>> {
        let order = self.order(run, self.profile.clone());
        self.sync(fleet, now_ms).await?;
        fleet.coordinator.dispatch_order(order.clone(), &[])?;
        let mut now_ms = now_ms + 10;
        let deadline = std::time::Instant::now() + Duration::from_secs(120);
        while std::time::Instant::now() < deadline {
            self.sync(fleet, now_ms).await?;
            if let Some((_, assignment)) = fleet
                .coordinator
                .assignments()
                .find(|(key, _)| **key == order.attempt)
                && let AttemptState::Completed { output } = &assignment.state
            {
                return Ok(output.clone());
            }
            now_ms += 50;
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        Err(format!("{run} never completed").into())
    }

    fn proof(&self, run: &str) -> Result<String, Box<dyn Error>> {
        let workspace = self.worker.workspace(&attempt("ORB-J05", run))?;
        Ok(fs::read_to_string(workspace.join("provider-proof.txt"))?)
    }

    fn launches(&self) -> usize {
        fs::read_to_string(&self.launches).map_or(0, |log| log.lines().count())
    }

    fn refuses_directly(&mut self, run: &str, profile: Profile) -> TestResult {
        let before = self.launches();
        let order = self.order(run, profile);
        receive_batch(
            &mut self.worker,
            &mut self.device,
            Some(order.clone()),
            Vec::new(),
        )?;
        let event = wait_for_event(&mut self.worker, &mut self.device, 5000)?;
        assert_eq!(
            event.report.status,
            Status::PreparationFailed { can_retry: false },
            "{run}"
        );
        assert_eq!(self.launches(), before, "{run} reached the provider");
        Ok(())
    }
}

fn leaks(
    root: &Path,
    members: &[&Member],
    canaries: &[&str],
) -> Result<Vec<String>, Box<dyn Error>> {
    let tokens: Vec<&Path> = members
        .iter()
        .map(|member| member.token.as_path())
        .collect();
    let mut found = Vec::new();
    files(root, &mut found)?;
    let mut leaked = Vec::new();
    for path in found
        .iter()
        .filter(|path| !tokens.contains(&path.as_path()))
    {
        let bytes = fs::read(path)?;
        for canary in canaries {
            if contains(&bytes, canary) {
                leaked.push(format!("{canary} in {}", path.display()));
            }
        }
    }
    for member in members {
        for canary in canaries {
            if contains(&member.wire, canary) {
                leaked.push(format!("{canary} on the wire of {}", member.node.0));
            }
        }
    }
    Ok(leaked)
}

#[tokio::test]
async fn a_provider_token_stays_on_its_machine_and_only_the_reference_reaches_the_home()
-> TestResult {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let mut fleet = TestFleet::new(root)?;
    let mut desk = Member::join(&mut fleet, root, "desk", 3, Some(DESK)).await?;

    assert_eq!(desk.run(&mut fleet, "first", 1000).await?, "signed in");
    assert_eq!(desk.proof("first")?, checksum(&desk.token)?);
    assert!(contains(&desk.wire, REFERENCE));
    let (_, assignment) = fleet
        .coordinator
        .assignments()
        .find(|(key, _)| key.attempt_id.0 == "first")
        .ok_or("no assignment")?;
    assert_eq!(
        assignment
            .execution
            .as_deref()
            .map(|execution| execution.order.profile.account.as_str()),
        Some(REFERENCE)
    );
    assert_eq!(leaks(root, &[&desk], &[DESK])?, Vec::<String>::new());
    let planted = desk.state.join("planted");
    fs::write(&planted, format!("prefix {DESK} suffix"))?;
    let clean = desk.wire.len();
    desk.wire.extend(DESK.as_bytes());
    assert_eq!(
        leaks(root, &[&desk], &[DESK])?,
        [
            format!("{DESK} in {}", planted.display()),
            format!("{DESK} on the wire of {}", desk.node.0),
        ]
    );
    fs::remove_file(planted)?;
    desk.wire.truncate(clean);

    let mut desk = desk.restart(&mut fleet).await?;
    let advertised = desk.worker.poll(&mut desk.device, 2000)?;
    assert_eq!(advertised.profiles, vec![desk.profile.clone()]);
    assert_eq!(
        desk.run(&mut fleet, "after-restart", 2000).await?,
        "signed in"
    );
    assert_eq!(desk.launches(), 2);
    assert_eq!(leaks(root, &[&desk], &[DESK])?, Vec::<String>::new());

    fleet.coordinator.revoke(&desk.node)?;
    assert!(fleet.coordinator.worker_profiles().next().is_none());
    assert!(
        fleet
            .coordinator
            .dispatch_order(desk.order("revoked", desk.profile.clone()), &[])
            .is_err()
    );
    assert_eq!(desk.launches(), 2);
    Ok(())
}

#[tokio::test]
async fn one_account_signed_in_on_two_machines_keeps_each_token_where_it_was_entered() -> TestResult
{
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let mut fleet = TestFleet::new(root)?;
    let mut desk = Member::join(&mut fleet, root, "desk", 3, Some(DESK)).await?;
    let mut laptop = Member::join(&mut fleet, root, "laptop", 4, Some(LAPTOP)).await?;
    let mut stranger = Member::join(&mut fleet, root, "stranger", 5, None).await?;

    assert_eq!(desk.run(&mut fleet, "desk", 1000).await?, "signed in");
    assert_eq!(laptop.run(&mut fleet, "laptop", 1100).await?, "signed in");
    assert_eq!(desk.proof("desk")?, checksum(&desk.token)?);
    assert_eq!(laptop.proof("laptop")?, checksum(&laptop.token)?);
    assert_ne!(desk.proof("desk")?, laptop.proof("laptop")?);
    let references: Vec<_> = fleet
        .coordinator
        .worker_profiles()
        .flat_map(|(_, profiles, _, _)| profiles.iter().map(|profile| profile.account.clone()))
        .collect();
    assert_eq!(references, [REFERENCE, REFERENCE]);

    stranger.sync(&mut fleet, 1200).await?;
    let foreign = stranger.order("foreign", desk.profile.clone());
    assert!(fleet.coordinator.dispatch_order(foreign, &[]).is_err());
    stranger.refuses_directly("stranger", desk.profile.clone())?;
    assert_eq!(
        leaks(root, &[&desk, &laptop, &stranger], &[DESK, LAPTOP])?,
        Vec::<String>::new()
    );

    fleet.coordinator.revoke(&desk.node)?;
    let remaining: Vec<_> = fleet
        .coordinator
        .worker_profiles()
        .filter(|(_, profiles, _, _)| !profiles.is_empty())
        .map(|(node, _, _, _)| node.clone())
        .collect();
    assert_eq!(remaining, [laptop.node.clone()]);
    assert_eq!(
        laptop.run(&mut fleet, "after-revoke", 1300).await?,
        "signed in"
    );
    Ok(())
}

#[tokio::test]
async fn renamed_unknown_and_legacy_references_never_reach_a_provider() -> TestResult {
    let temp = tempfile::tempdir()?;
    let root = temp.path();
    let mut fleet = TestFleet::new(root)?;
    let mut desk = Member::join(&mut fleet, root, "desk", 3, Some(DESK)).await?;
    desk.sync(&mut fleet, 1000).await?;

    let renamed = Profile {
        account: "work-codex".to_owned(),
        ..desk.profile.clone()
    };
    assert!(configure(&desk.state, &root.join("desk").join("repo"), &renamed).is_err());
    let unknown = Profile {
        account: "system-claude".to_owned(),
        ..desk.profile.clone()
    };
    let other_project = Profile {
        project: 99,
        ..desk.profile.clone()
    };
    for (run, profile) in [
        ("renamed", renamed),
        ("unknown", unknown),
        ("other-project", other_project),
    ] {
        assert!(
            fleet
                .coordinator
                .dispatch_order(desk.order(run, profile.clone()), &[])
                .is_err(),
            "{run}"
        );
        desk.refuses_directly(run, profile)?;
    }

    let legacy = Member::join(&mut fleet, root, "legacy", 6, None).await?;
    let repo = fs::canonicalize(root.join("legacy").join("repo"))?;
    fs::create_dir_all(&legacy.state)?;
    fs::write(
        legacy.state.join("worker-profiles.json"),
        serde_json::to_vec(&serde_json::json!({
            "version": 1,
            "profiles": [{
                "folder": repo,
                "profile": {
                    "project": 5,
                    "repository": legacy.profile.repository,
                    "revision": 1,
                    "driver": "codex",
                    "account": LEGACY,
                    "grants": ["read"]
                }
            }]
        }))?,
    )?;
    let mut legacy = legacy.restart(&mut fleet).await?;
    legacy.sync(&mut fleet, 1100).await?;
    let advertised = legacy.worker.poll(&mut legacy.device, 1200)?;
    assert_eq!(advertised.profiles, Vec::new());
    legacy.refuses_directly("legacy", legacy.profile.clone())?;
    assert_eq!(
        leaks(root, &[&desk, &legacy], &[DESK])?,
        Vec::<String>::new()
    );
    assert!(!contains(&legacy.wire, LEGACY));
    assert!(
        !contains(&fs::read(root.join("home.redb"))?, LEGACY),
        "a legacy token reached the home"
    );
    assert_eq!(desk.launches() + legacy.launches(), 0);
    Ok(())
}
