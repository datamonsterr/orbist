use super::{
    Arc, AtomicBool, Command, Coordinator, Device, DeviceKey, Error, Journal, MemoryTransport,
    Order, Ordering, Path, Reservation, Role, Setup, Store, TestFleet, TestResult, Timestamp,
    Worker, address, attempt, configure, desktop, exchange, fs, identity, offered_order, sync_once,
    wait_for_event,
};
use orbist_domain::projects::{NavigationTarget, ProjectId};
use orbist_engine::{desktop::fleet, work};
use orbist_fleet::transfer::{Move, Stage};
use orbist_protocol::{
    Capture, Command as Request, RequestId,
    fleet::{Action, Participation, Proposal},
};

struct Journey {
    fleet: TestFleet,
    source: Worker,
    left: Device,
    target: Worker,
    right: Device,
    transport: MemoryTransport,
    order: Order,
    now: u64,
}

impl Journey {
    async fn new(root: &Path) -> Result<Self, Box<dyn Error>> {
        let (mut fleet, mut left, mut source, mut order) = offered_order(root).await?;
        let repo = root.join("repo");
        let project = work::register(&mut fleet.coordinator, &repo, std::slice::from_ref(&repo))?;
        work::create_project(&mut fleet.coordinator, project, "app")?;
        let task = work::submit(
            &mut fleet.coordinator,
            "captain",
            &Request::Ask {
                request: RequestId("move".into()),
                target: NavigationTarget::Project(project),
                capture: Capture::Typed("build".into()),
            },
        )?
        .ok_or("missing task")?
        .task;
        order.attempt = attempt(&task.0, "1");
        fleet.coordinator.dispatch_order(order.clone(), &[])?;
        for now in [1010, 1020] {
            sync_once(&mut fleet, &mut left, &mut source, now).await?;
        }
        for now in [1030, 1040] {
            wait_for_event(&mut source, &mut left, now)?;
            sync_once(&mut fleet, &mut left, &mut source, now).await?;
        }
        let transport = fleet.network.bind(identity("right"), address(3));
        let mut right = Device::new(DeviceKey::generate()?, Role::Worker);
        right.accept_offer(fleet.coordinator.issue_offer(
            "right",
            Role::Worker,
            Timestamp(100_000),
        )?);
        exchange(
            &mut fleet.coordinator,
            &fleet.home,
            &mut right,
            &transport,
            Timestamp(1050),
        )
        .await?;
        let target = Worker::open(
            &root.join("destination"),
            &source.programs,
            &identity("right").node_key,
        )?;
        let mut journey = Self {
            fleet,
            source,
            left,
            target,
            right,
            transport,
            order,
            now: 1050,
        };
        journey.reconcile()?;
        journey.destination().await?;
        assert!(journey.preview().is_err_and(|e| e.contains("Approve")));
        configure(&journey.target.directory, &repo, &journey.order.profile)?;
        journey.destination().await?;
        Ok(journey)
    }

    fn reconcile(&mut self) -> TestResult {
        let _ = desktop::prepare_runs(
            &mut self.fleet.coordinator,
            Setup {
                data: &self.source.directory,
                programs: &self.source.programs,
            },
        )?;
        Ok(())
    }

    fn reopen(&mut self, root: &Path) -> Result<Arc<AtomicBool>, Box<dyn Error>> {
        let lease = Arc::new(AtomicBool::new(true));
        let coord = &mut self.fleet.coordinator;
        *coord = Coordinator::new(identity("home"), address(1));
        *coord = Coordinator::restore(
            identity("home"),
            address(1),
            Journal(Store::open(&root.join("home.redb"))?, lease.clone()),
        )?;
        Ok(lease)
    }

    async fn destination(&mut self) -> TestResult {
        self.now += 10;
        std::mem::swap(&mut self.transport, &mut self.fleet.transport);
        sync_once(&mut self.fleet, &mut self.right, &mut self.target, self.now).await?;
        std::mem::swap(&mut self.transport, &mut self.fleet.transport);
        Ok(())
    }

    async fn origin(&mut self) -> TestResult {
        self.now += 10;
        sync_once(&mut self.fleet, &mut self.left, &mut self.source, self.now).await
    }

    fn preview(&mut self) -> Result<(), String> {
        fleet::apply(
            &mut self.fleet.coordinator,
            &Action::PreviewMove {
                attempt: self.order.attempt.clone(),
                worker: self.target.node.clone(),
            },
            self.now,
        )
    }

    fn card(&self) -> Result<Proposal, Box<dyn Error>> {
        fleet::view(&self.fleet.coordinator, self.now)?
            .proposals
            .into_iter()
            .next()
            .ok_or_else(|| "missing proposal".into())
    }

    async fn export(&mut self) -> Result<Proposal, Box<dyn Error>> {
        self.destination().await?;
        self.destination().await?;
        self.origin().await?;
        self.origin().await?;
        self.card()
    }

    async fn deliver(&mut self) -> TestResult {
        self.destination().await?;
        self.destination().await?;
        self.origin().await?;
        self.origin().await?;
        self.destination().await
    }

    async fn import(&mut self) -> TestResult {
        self.deliver().await?;
        self.destination().await
    }

    async fn finish_successor(&mut self, root: &Path, order: Order, path: &Path) -> TestResult {
        use super::{Status, receive_batch};

        self.destination().await?;
        self.destination().await?;
        assert_eq!(self.right.executions(), 1);
        // Lose contact after launch, before the home observes the start.
        self.reopen(root)?;
        receive_batch(
            &mut self.target,
            &mut self.right,
            Some(order.clone()),
            vec![],
        )?;
        for status in [Status::Started, Status::Completed] {
            let event = wait_for_event(&mut self.target, &mut self.right, self.now)?;
            assert_eq!(event.report.status, status);
            self.destination().await?;
        }
        self.reopen(root)?;
        let execution = self
            .fleet
            .coordinator
            .assignment(&order.attempt)
            .and_then(|a| a.execution.as_ref())
            .ok_or("missing execution")?;
        let [start, end] = execution.events.as_slice() else {
            return Err("expected one start and one result".into());
        };
        let stamp = start.started.as_ref().ok_or("missing start stamp")?;
        assert_eq!(stamp.machine, self.target.node.0);
        assert_eq!(Path::new(&stamp.workspace), path);
        assert_eq!(
            fs::read_to_string(path.join("worker-proof.txt"))?.trim(),
            stamp.pid.to_string()
        );
        assert_eq!(end.report.summary, "e2e completed");

        // Replaying either order after settlement must have no external effect.
        receive_batch(
            &mut self.source,
            &mut self.left,
            Some(self.order.clone()),
            vec![],
        )?;
        receive_batch(&mut self.target, &mut self.right, Some(order), vec![])?;
        assert_eq!(self.left.executions(), 1);
        assert_eq!(self.right.executions(), 1);
        assert_eq!(
            fs::read_to_string(root.join("launches"))?,
            "launch\nlaunch\n"
        );
        Ok(())
    }

    fn unchanged(&self) -> TestResult {
        let home = &self.fleet.coordinator;
        assert_eq!(
            home.assignment(&self.order.attempt)
                .ok_or("source lost")?
                .node,
            self.order.worker
        );
        assert_eq!(
            home.assignments()
                .filter(|(id, _)| id.task_id == self.order.attempt.task_id)
                .count(),
            1
        );
        assert_eq!(self.right.executions(), 0);
        Ok(())
    }
}

#[tokio::test]
async fn transfer_refuses_gitlinks_lfs_and_folders_before_reassignment() -> TestResult {
    let temp = tempfile::tempdir()?;
    let mut j = Journey::new(temp.path()).await?;
    let src = j.source.workspace(&j.order.attempt)?;
    let git = |args: &[&str]| -> Result<String, Box<dyn Error>> {
        let out = Command::new("git").current_dir(&src).args(args).output()?;
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        Ok(String::from_utf8(out.stdout)?.trim().to_owned())
    };
    let head = git(&["rev-parse", "HEAD"])?;
    git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        "160000",
        &head,
        "vendor",
    ])?;
    for expected in ["submodules", "Git LFS", "Folder-only"] {
        j.preview()?;
        let card = j.export().await?;
        assert!(card.blocked && card.detail.contains(expected), "{card:?}");
        assert!(fleet::apply(&mut j.fleet.coordinator, &card.action, j.now).is_err());
        j.unchanged()?;
        fleet::apply(
            &mut j.fleet.coordinator,
            &Action::Cancel { id: card.id },
            j.now,
        )?;
        match expected {
            "submodules" => {
                git(&["update-index", "--force-remove", "vendor"])?;
                fs::write(src.join(".gitattributes"), "*.bin filter=lfs\n")?;
                fs::write(
                    src.join("large.bin"),
                    format!(
                        "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 4096\n",
                        "a".repeat(64)
                    ),
                )?;
                for driver in ["clean", "smudge", "process"] {
                    git(&[
                        "config",
                        &format!("filter.lfs.{driver}"),
                        "touch filter-ran; cat",
                    ])?;
                }
            }
            "Git LFS" => {
                assert!(!src.join("filter-ran").exists());
                fs::rename(src.join(".git"), src.join("detached"))?;
            }
            _ => {}
        }
    }
    Ok(())
}

#[tokio::test]
async fn transfer_first_mate_preview_excludes_ignored_files_and_expires_on_instructions()
-> TestResult {
    let temp = tempfile::tempdir()?;
    let mut j = Journey::new(temp.path()).await?;
    let src = j.source.workspace(&j.order.attempt)?;
    fs::write(src.join(".gitignore"), "*.log\n")?;
    fs::write(src.join("secret.log"), "ignored")?;
    let task = &j.order.attempt.task_id;
    let reply = crate::tools::act(
        &mut j.fleet.coordinator,
        "global",
        "task_assign",
        serde_json::json!({"task":task.0, "worker":j.target.node.0}),
    )?;
    assert_eq!(reply["status"], "pending approval");
    let card = j.export().await?;
    assert!(!card.blocked && card.title.contains("right"), "{card:?}");
    for term in [
        "bytes",
        "worker-proof.txt",
        "Ignored",
        "new session",
        "codex",
    ] {
        assert!(card.detail.contains(term), "{card:?}");
    }
    assert!(!card.detail.contains("secret.log"));
    work::instruct(
        &mut j.fleet.coordinator,
        NavigationTarget::Project(ProjectId(1)),
        "new guidance",
    )?;
    assert!(j.card()?.blocked);
    assert!(fleet::apply(&mut j.fleet.coordinator, &card.action, j.now).is_err());
    j.unchanged()
}

#[tokio::test]
async fn transfer_waits_for_children_even_after_a_stop_request() -> TestResult {
    let temp = tempfile::tempdir()?;
    let mut j = Journey::new(temp.path()).await?;
    let mut child = j.order.clone();
    child.attempt = attempt("dependent", "1");
    child.origin.clone_from(&j.order.attempt.task_id.0);
    desktop::fleet::delegate(&mut j.fleet.coordinator, &child.origin, "dependent")?;
    j.fleet.coordinator.dispatch_order(child.clone(), &[])?;
    assert!(j.preview().is_err());
    j.fleet.coordinator.stop_order(&child.attempt)?;
    assert!(j.preview().is_err());
    j.unchanged()
}

#[tokio::test]
async fn transfer_refuses_a_busy_import_checkout() -> TestResult {
    let temp = tempfile::tempdir()?;
    let mut j = Journey::new(temp.path()).await?;
    j.preview()?;
    let card = j.export().await?;
    fleet::apply(&mut j.fleet.coordinator, &card.action, j.now)?;
    let target = j
        .target
        .directory
        .join("worktrees/handoff-imports")
        .join(&card.id);
    let _lease = Reservation::turn(&target, "busy")?;
    j.import().await?;
    assert!(j.card()?.detail.contains("busy"));
    assert!(!target.exists());
    j.unchanged()
}

#[tokio::test]
async fn transfer_rechecks_readiness_after_confirmation_restart() -> TestResult {
    let temp = tempfile::tempdir()?;
    let mut j = Journey::new(temp.path()).await?;
    j.preview()?;
    let card = j.export().await?;
    fleet::apply(&mut j.fleet.coordinator, &card.action, j.now)?;
    j.reopen(temp.path())?;
    assert_eq!(j.card()?.id, card.id);
    fleet::apply(&mut j.fleet.coordinator, &card.action, j.now)?;
    j.deliver().await?;
    // Lose two restore replies. The coordinator resends the last chunk after
    // restart and the destination recovers the same verified import from disk.
    for _ in 0..2 {
        assert!(matches!(
            j.target.transfer_reply,
            Some(super::Transfer::Restored { .. })
        ));
        j.unchanged()?;
        drop(j.target);
        j.target = Worker::open(
            &temp.path().join("destination"),
            &j.source.programs,
            &identity("right").node_key,
        )?;
        j.reopen(temp.path())?;
        j.destination().await?;
    }
    j.destination().await?;
    assert_eq!(Move::list(&j.fleet.coordinator)?[0].stage, Stage::Restored);
    let lease = j.reopen(temp.path())?;
    j.destination().await?;
    lease.store(false, Ordering::Relaxed);
    j.reconcile()?;
    j.unchanged()?;
    lease.store(true, Ordering::Relaxed);
    fleet::set_participation(
        &mut j.fleet.coordinator,
        &j.target.node,
        Participation::Paused,
    )?;
    j.reconcile()?;
    j.unchanged()?;
    fleet::set_participation(
        &mut j.fleet.coordinator,
        &j.target.node,
        Participation::Automatic,
    )?;
    j.target.max_concurrent = 0;
    j.destination().await?;
    j.reconcile()?;
    j.unchanged()?;
    j.target.max_concurrent = 1;
    j.destination().await?;
    j.now += 60_000;
    j.origin().await?;
    j.reconcile()?;
    j.unchanged()?;
    j.destination().await?;
    j.reconcile()?;
    let _lease = j.reopen(temp.path())?;
    fleet::apply(&mut j.fleet.coordinator, &card.action, j.now)?;
    j.reconcile()?;
    let home = &j.fleet.coordinator;
    let successor = attempt(&j.order.attempt.task_id.0, "2");
    let new = home.assignment(&successor).ok_or("missing successor")?;
    assert_eq!(new.node, j.target.node);
    assert_eq!(
        new.execution
            .as_ref()
            .ok_or("missing order")?
            .order
            .handoff
            .as_ref(),
        Some(&card.id)
    );
    assert!(
        home.assignment(&j.order.attempt)
            .is_some_and(|a| a.state.is_final())
    );
    assert_eq!(
        home.assignments()
            .filter(|(id, _)| id.task_id == successor.task_id)
            .count(),
        2
    );
    assert_eq!(Move::list(home)?[0].stage, Stage::Finished);
    let order = &new.execution.as_ref().ok_or("missing execution")?.order;
    let path =
        crate::transfer::imported(&j.target.directory, &card.id, &order.profile, &successor)?;
    assert_eq!(
        fs::read(path.join("worker-proof.txt"))?,
        fs::read(
            j.source
                .workspace(&j.order.attempt)?
                .join("worker-proof.txt")
        )?
    );
    j.finish_successor(temp.path(), order.clone(), &path).await
}

#[tokio::test]
async fn transfer_preview_without_manifest_shows_a_blocked_card() -> TestResult {
    let temp = tempfile::tempdir()?;
    let mut j = Journey::new(temp.path()).await?;
    j.preview()?;
    let card = j.export().await?;
    assert!(!card.blocked, "{card:?}");
    let mut moving = Move::list(&j.fleet.coordinator)?
        .into_iter()
        .find(|m| m.stage == Stage::Preview)
        .ok_or("missing preview")?;
    moving.manifest = None;
    moving
        .save(&mut j.fleet.coordinator)
        .map_err(|e| format!("{e:?}"))?;
    let view = fleet::view(&j.fleet.coordinator, j.now)?;
    let card = view.proposals.first().ok_or("missing proposal")?;
    assert!(
        card.blocked && card.detail.contains("preview again"),
        "{card:?}"
    );
    assert_ne!(view.workers.len(), 0);
    assert!(fleet::apply(&mut j.fleet.coordinator, &card.action, j.now).is_err());
    j.unchanged()
}
