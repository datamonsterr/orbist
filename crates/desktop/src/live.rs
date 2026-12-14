use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::net::SocketAddr;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

use anyhow::Context as _;
use orbist_domain::projects::{NavigationTarget, ProjectId};
use orbist_engine::desktop::{self, Decision};
use orbist_engine::execution::{Custodian, Harness, Programs};
use orbist_engine::work;
use orbist_fleet::Coordinator;
use orbist_protocol::{Capture, Command, NodeKey, PeerIdentity, RequestId, TailnetId};
use orbist_store::{Change, Record, Scope, Store};

use crate::card::{Card, Chip, Hotkey, primary, secondary};
use crate::cases::crew_card;
use crate::model::{
    CrewState, Crewmate, Event, FirstMate, Notice, PodSize, Provider, Quota, Resume, Speaker, Turn,
    Workspace,
};
use crate::settings::SettingsSection;
use crate::sources::SettingsSources;

mod prefs;
mod runs;
mod settings;

use prefs::Prefs;

const PRINCIPAL: &str = "captain";
const GLOBAL: &str = "global";
const PREFS: &str = "desktop";

pub fn data_dir() -> anyhow::Result<PathBuf> {
    if let Some(chosen) = std::env::var_os("ORBIST_DATA_DIR") {
        return Ok(chosen.into());
    }
    let home = || {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .context("HOME is not set")
    };
    Ok(if cfg!(target_os = "macos") {
        home()?.join("Library/Application Support/Orbist")
    } else if cfg!(windows) {
        PathBuf::from(std::env::var_os("APPDATA").context("APPDATA is not set")?).join("Orbist")
    } else {
        match std::env::var_os("XDG_DATA_HOME") {
            Some(data) => PathBuf::from(data).join("orbist"),
            None => home()?.join(".local/share/orbist"),
        }
    })
}

fn downloads() -> anyhow::Result<PathBuf> {
    if let Some(chosen) = std::env::var_os("XDG_DOWNLOAD_DIR") {
        return Ok(chosen.into());
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .context("HOME is not set")?;
    Ok(PathBuf::from(home).join("Downloads"))
}

pub fn save_copy(folder: &Path, name: &str, into: &Path) -> Result<PathBuf, String> {
    let inside = Path::new(name)
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    let source = folder.join(name);
    if !inside || !source.is_file() {
        return Err(tr!("This file is not on this computer").to_owned());
    }
    let file = Path::new(source.file_name().unwrap_or_default());
    let part = |part: Option<&std::ffi::OsStr>| {
        part.map_or_else(String::new, |part| part.to_string_lossy().into_owned())
    };
    let (stem, extension) = (part(file.file_stem()), part(file.extension()));
    fs::create_dir_all(into).map_err(|error| error.to_string())?;
    let mut number = 1_u32;
    loop {
        let mut name = match number {
            1 => stem.clone(),
            _ => format!("{stem} ({number})"),
        };
        if !extension.is_empty() {
            name = format!("{name}.{extension}");
        }
        let target = into.join(name);
        match fs::File::create_new(&target) {
            Ok(mut made) => {
                return fs::File::open(&source)
                    .and_then(|mut read| std::io::copy(&mut read, &mut made))
                    .map(|_| target)
                    .map_err(|error| error.to_string());
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => number += 1,
            Err(error) => return Err(error.to_string()),
        }
    }
}

pub struct Home {
    coordinator: RefCell<Coordinator>,
    desktop: Store,
    prefs: RefCell<Prefs>,
    computer: String,
    requests: RefCell<u64>,
    custodian: RefCell<Custodian>,
    host: runs::Host,
}

impl Home {
    pub fn open(folder: &Path) -> anyhow::Result<Rc<Self>> {
        Self::open_with(folder, Programs::installed())
    }

    pub fn open_with(folder: &Path, programs: Programs) -> anyhow::Result<Rc<Self>> {
        fs::create_dir_all(folder)
            .with_context(|| format!("cannot create {}", folder.display()))?;
        let identity = PeerIdentity {
            node_key: NodeKey("local".to_owned()),
            tailnet_id: TailnetId("local".to_owned()),
            device_name: "This computer".to_owned(),
        };
        let address = SocketAddr::from(([127, 0, 0, 1], 0));
        let engine = Store::open(&folder.join("home.redb"))?;
        let coordinator = Coordinator::restore(identity, address, engine)?;
        let desktop = Store::open(&folder.join("desktop.redb"))?;
        let prefs = desktop
            .records(Scope::Engine)?
            .into_iter()
            .find(|record| record.key == PREFS)
            .map(|record| serde_json::from_value(record.value))
            .transpose()
            .context("the saved desktop settings are unreadable")?
            .unwrap_or_default();
        let home = Rc::new(Self {
            host: runs::Host::new(folder, programs),
            coordinator: RefCell::new(coordinator),
            desktop,
            prefs: RefCell::new(prefs),
            computer: "This computer".to_owned(),
            requests: RefCell::new(0),
            custodian: RefCell::new(Custodian::default()),
        });
        desktop::recover_runs(&mut home.coordinator(), home.host.setup())
            .context("cannot recover the interrupted runs")?;
        Ok(home)
    }

    #[must_use]
    pub fn coordinator(&self) -> std::cell::RefMut<'_, Coordinator> {
        self.coordinator.borrow_mut()
    }

    #[must_use]
    pub fn decisions(&self) -> Vec<Decision> {
        desktop::decisions(&self.coordinator()).unwrap_or_default()
    }

    fn change<T>(&self, edit: impl FnOnce(&mut Prefs) -> T) -> T {
        let mut prefs = self.prefs.borrow_mut();
        let outcome = edit(&mut prefs);
        let saved = serde_json::to_value(&*prefs)
            .map_err(anyhow::Error::from)
            .and_then(|value| {
                let record = Record {
                    scope: Scope::Engine,
                    key: PREFS.to_owned(),
                    updated_at: 0,
                    value,
                };
                Ok(self.desktop.apply(&[Change::Put(record)])?)
            });
        if let Err(error) = saved {
            eprintln!("Cannot save the desktop settings: {error:#}");
        }
        outcome
    }
}

const fn provider(harness: Harness) -> Provider {
    match harness {
        Harness::Claude => Provider::Claude,
        Harness::Codex => Provider::Codex,
        Harness::Antigravity => Provider::Antigravity,
        Harness::Cursor => Provider::Cursor,
        Harness::Grok => Provider::Grok,
        Harness::Pi => Provider::Pi,
    }
}

fn target(mate: &str) -> Option<NavigationTarget> {
    if mate == GLOBAL {
        return Some(NavigationTarget::Global);
    }
    let number = mate.strip_prefix("project/")?.parse().ok()?;
    Some(NavigationTarget::Project(ProjectId(number)))
}

pub struct LiveWorkspace {
    home: Rc<Home>,
    first_mates: Vec<FirstMate>,
    cards: HashMap<String, Vec<Card>>,
    updates: HashMap<String, String>,
    notices: Vec<(Notice, String, String)>,
    quotas: Vec<Quota>,
}

impl LiveWorkspace {
    #[must_use]
    pub fn new(home: Rc<Home>) -> Self {
        let mut workspace = Self {
            home,
            first_mates: Vec::new(),
            cards: HashMap::new(),
            updates: HashMap::new(),
            notices: Vec::new(),
            quotas: Vec::new(),
        };
        workspace.read();
        workspace
    }

    fn read(&mut self) {
        let mut accounts = self.home.accounts();
        accounts.retain(|account| !account.paused);
        accounts.sort_by_key(|account| (account.sign_in.harness, !account.first_mate));
        accounts.dedup_by_key(|account| account.sign_in.harness);
        let mut metered: Vec<(Harness, String)> = accounts
            .into_iter()
            .map(|account| (account.sign_in.harness, account.sign_in.identity))
            .collect();
        for (harness, system) in desktop::system_logins(&mut self.home.coordinator()) {
            if metered.iter().all(|(known, _)| *known != harness) {
                metered.push((harness, system));
            }
        }
        metered.sort_by_key(|(harness, _)| *harness);
        self.quotas = metered
            .into_iter()
            .map(|(harness, identity)| Quota {
                provider: provider(harness),
                used_percent: self.home.meter(&identity).used,
            })
            .collect();
        let projects = desktop::projects(&self.home.coordinator()).unwrap_or_default();
        self.add_mate(NavigationTarget::Global, None);
        for project in &projects {
            self.add_mate(NavigationTarget::Project(project.id), Some(project));
        }
    }

    fn add_mate(&mut self, target: NavigationTarget, project: Option<&desktop::Project>) {
        let id = target.conversation().0;
        let home = self.home.coordinator.borrow();
        let finished = work::finished_tasks(&home).unwrap_or_default();
        let runs = desktop::runs(&home).unwrap_or_default();
        let mut crew = Vec::new();
        let mut cards = Vec::new();
        for task in work::tasks(&home, target).unwrap_or_default() {
            let key = task.id.0.clone();
            let question = work::blocked(&home, &key)
                .unwrap_or_default()
                .into_iter()
                .next();
            let run = runs.iter().find(|run| run.task == key);
            let approval = self.home.approval(&key);
            let asking = question.is_some() || approval.is_some();
            let state = runs::state_of(asking, finished.contains(&key), run);
            let title = task.input.lines().next().unwrap_or_default().to_owned();
            let mate = Crewmate {
                key: key.clone(),
                title,
                provider: run.map_or(Provider::Claude, runs::provider_of),
                state,
                size: PodSize::Small,
                note: question
                    .clone()
                    .or_else(|| approval.as_ref().map(|approval| approval.summary.clone()))
                    .unwrap_or_else(|| runs::note_of(state, run)),
                machine: self.home.computer.clone(),
                elapsed: run.map_or_else(String::new, runs::elapsed_of),
                files: String::new(),
                steps_done: 0,
                steps_total: 0,
            };
            if let Some(question) = &question {
                let open = work::notice_state(&home, question)
                    .ok()
                    .flatten()
                    .is_some_and(|state| state == work::NoticeState::Open);
                if open {
                    let text = tr!("{key}: {question}", key = key, question = question);
                    let notice = Notice {
                        id: question.clone(),
                        text,
                    };
                    self.notices.push((notice, id.clone(), key.clone()));
                }
                let byline = format!("{key} · {}", mate.machine);
                let card = Card::new(&key, Chip::Decision, &mate.title, &byline)
                    .lead(question)
                    .action(primary("Answer"))
                    .action(secondary("Not now", Hotkey::Primary("shift-m")));
                cards.push(card);
                self.updates.insert(key.clone(), question.clone());
            } else if let Some(approval) = approval {
                let byline = format!("{key} · {}", mate.machine);
                let card = Card::new(&approval.id, Chip::RequiredAction, &mate.title, &byline)
                    .lead(&approval.summary)
                    .action(primary("Allow once"))
                    .action(secondary("Deny", Hotkey::Primary("shift-m")));
                cards.push(card);
            } else {
                if matches!(state, CrewState::Landed | CrewState::Failed) {
                    cards.push(crew_card(&mate));
                }
                self.updates.insert(key.clone(), format!("{key}:{state:?}"));
            }
            crew.push(mate);
        }
        let history = work::history(&home, target)
            .unwrap_or_default()
            .into_iter()
            .map(|turn| Turn {
                speaker: Speaker::Captain,
                text: turn.text,
            })
            .collect();
        self.cards.insert(id.clone(), cards);
        self.first_mates.push(FirstMate {
            id,
            name: project.map_or_else(
                || "Global".to_owned(),
                |project| project.settings.name.clone(),
            ),
            folder: project.map(|project| project.folder.to_string_lossy().into_owned()),
            branch: None,
            purpose: project.map_or_else(
                || tr!("Everything that belongs to no one project").to_owned(),
                |project| project.settings.goal.clone(),
            ),
            crew,
            history,
        });
    }
}

impl Workspace for LiveWorkspace {
    fn first_mates(&self) -> &[FirstMate] {
        &self.first_mates
    }

    fn quotas(&self) -> &[Quota] {
        &self.quotas
    }

    fn computer(&self) -> &str {
        &self.home.computer
    }

    fn needs_first_run(&self) -> bool {
        !self.home.prefs.borrow().first_run_done
    }

    fn general_settings(&self) -> &[SettingsSection] {
        &[]
    }

    fn sources(&self) -> &dyn SettingsSources {
        &*self.home
    }

    fn deck(&self, id: &str) -> Vec<Card> {
        self.cards.get(id).cloned().unwrap_or_default()
    }

    fn resume(&self) -> Option<Resume> {
        let home = self.home.coordinator.borrow();
        let drafts = self
            .first_mates
            .iter()
            .filter_map(|mate| {
                let draft = work::draft(&home, target(&mate.id)?).ok().flatten()?;
                Some((mate.id.clone(), draft))
            })
            .collect();
        let active = work::selected(&home, PRINCIPAL)
            .ok()
            .flatten()
            .unwrap_or(NavigationTarget::Global)
            .conversation()
            .0;
        Some(Resume {
            active,
            recent: self.home.prefs.borrow().recent.clone(),
            drafts,
        })
    }

    fn ask(&self, mate: &str, text: &str) -> bool {
        let Some(target) = target(mate) else {
            return false;
        };
        let number = {
            let mut requests = self.home.requests.borrow_mut();
            *requests += 1;
            *requests
        };
        let started = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        let command = Command::Ask {
            request: RequestId(format!("desktop-{started}-{number}")),
            target,
            capture: Capture::Typed(text.to_owned()),
        };
        let outcome = work::submit(&mut self.home.coordinator(), PRINCIPAL, &command);
        match outcome {
            Ok(receipt) => receipt.is_some_and(|receipt| self.home.start(&receipt.task.0)),
            Err(error) => {
                eprintln!("Cannot take the ask: {error}");
                false
            }
        }
    }

    fn save_draft(&self, mate: &str, text: &str) {
        let Some(target) = target(mate) else {
            return;
        };
        let command = Command::SaveDraft {
            target,
            text: text.to_owned(),
        };
        if let Err(error) = work::submit(&mut self.home.coordinator(), PRINCIPAL, &command) {
            eprintln!("Cannot keep the draft: {error}");
        }
    }

    fn viewing(&self, mate: &str, recent: &[String]) {
        let Some(target) = target(mate) else {
            return;
        };
        if let Err(error) = work::select(&mut self.home.coordinator(), PRINCIPAL, target) {
            eprintln!("Cannot remember the view: {error}");
        }
        if self.home.prefs.borrow().recent != recent {
            self.home.change(|prefs| prefs.recent = recent.to_vec());
        }
    }

    fn finish_first_run(&self) {
        self.home.change(|prefs| prefs.first_run_done = true);
    }

    fn save_artifact(&self, mate: &str, name: &str) -> Result<PathBuf, String> {
        let folder = self
            .first_mates
            .iter()
            .find(|known| known.id == mate)
            .and_then(|known| known.folder.as_deref())
            .ok_or_else(|| tr!("This file is not on this computer").to_owned())?;
        let into = downloads().map_err(|error| error.to_string())?;
        save_copy(Path::new(folder), name, &into)
    }

    fn decide(&self, card: &Card, answer: &str, replies: bool) -> Result<(), String> {
        if card.chip == Chip::Attention && answer == "Retry" {
            self.home.start(&card.id);
            return Ok(());
        }
        if card.chip == Chip::RequiredAction {
            return self.home.decide_approval(&card.id, answer == "Allow once");
        }
        let seen = self.updates.get(&card.id).cloned().unwrap_or_default();
        let question = self.updates.get(&card.id).filter(|_| replies);
        let mut home = self.home.coordinator();
        if let Some(question) = question
            && card.chip == Chip::Decision
        {
            desktop::answer(&mut home, &card.id, question, answer)
                .map_err(|error| error.to_string())
        } else {
            desktop::record_decision(&mut home, &card.id, &seen, answer)
                .map_err(|error| error.to_string())
        }
    }

    fn notices(&self) -> Vec<Notice> {
        self.notices
            .iter()
            .map(|(notice, ..)| notice.clone())
            .collect()
    }

    fn follow(&self, notice: &str) -> Option<(String, String)> {
        let (_, mate, task) = self.notices.iter().find(|(known, ..)| known.id == notice)?;
        let link = work::Link {
            target: target(mate)?,
            task,
            notice,
        };
        work::follow(&mut self.home.coordinator(), PRINCIPAL, &link).ok()?;
        Some((mate.clone(), task.clone()))
    }

    fn activity(&self, mate: &str) -> Vec<Event> {
        let Some(known) = self.first_mates.iter().find(|known| known.id == mate) else {
            return Vec::new();
        };
        let runs = desktop::runs(&self.home.coordinator()).unwrap_or_default();
        known
            .crew
            .iter()
            .filter_map(|crew| {
                let run = runs.iter().find(|run| run.task == crew.key)?;
                runs::event_of(crew, run)
            })
            .collect()
    }

    fn pump(&self) -> bool {
        self.home.pump()
    }

    fn login_mode(&self, mate: &str) -> String {
        desktop::login_mode(&mut self.home.coordinator(), mate)
            .unwrap_or_else(|_| "Auto".to_owned())
    }

    fn choose_login(&self, mate: &str, mode: &str) -> Result<(), String> {
        desktop::choose_login(
            &mut self.home.coordinator(),
            self.home.host.setup(),
            mate,
            mode,
        )
        .map_err(|error| error.to_string())
    }

    fn tool_budget(&self, key: &str) -> Option<(usize, usize, bool)> {
        self.home.tool_budget(key)
    }

    fn refreshed(&self) -> Option<Rc<dyn Workspace>> {
        Some(Rc::new(Self::new(Rc::clone(&self.home))))
    }
}
