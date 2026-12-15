use std::{
    collections::HashMap,
    path::PathBuf,
    sync::mpsc::{Sender, channel},
    thread,
};

use orbist_engine::{
    desktop::{self, Ruled, RunState, Setup},
    execution::{Ask, Client, Programs, ToolServer, Turn},
    work,
};
use orbist_fleet::{Coordinator, ReplicaError};
use orbist_protocol::{Command, LocalReply, LocalRequest, LocalView};
use orbist_store::{Change, Record, Scope};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot, watch};

use crate::{
    settings, tools,
    view::{self, EARLIER_PRINCIPAL, PRINCIPAL},
};

pub(crate) enum Report {
    Session(String, String),
    Ask(String, Ask, Sender<bool>),
    Done(String, Result<Turn, String>),
}

struct Reporter {
    task: String,
    reports: mpsc::UnboundedSender<Report>,
}

impl Client for Reporter {
    fn started(&self, session: &str) {
        drop(
            self.reports
                .send(Report::Session(self.task.clone(), session.to_owned())),
        );
    }

    fn allow(&self, ask: &Ask) -> bool {
        let (answer, decided) = channel();
        let asked = Report::Ask(self.task.clone(), ask.clone(), answer);
        self.reports.send(asked).is_ok() && decided.recv().unwrap_or(false)
    }
}

type Waiter = Box<dyn FnOnce(bool)>;

pub(crate) struct Service {
    data: PathBuf,
    programs: Programs,
    actions: ToolServer,
    reports: mpsc::UnboundedSender<Report>,
    waiting: HashMap<String, Vec<Waiter>>,
    views: watch::Sender<LocalView>,
}

fn refused(reason: &impl ToString) -> LocalReply {
    LocalReply::Refused {
        reason: reason.to_string(),
    }
}

fn done<E: ToString>(outcome: Result<(), E>) -> LocalReply {
    outcome.map_or_else(|error| refused(&error), |()| LocalReply::Done)
}

impl Service {
    pub(crate) fn start(
        home: &mut Coordinator,
        data: PathBuf,
        programs: Programs,
        actions: ToolServer,
    ) -> Result<(Self, mpsc::UnboundedReceiver<Report>), ReplicaError> {
        let (reports, received) = mpsc::unbounded_channel();
        let setup = Setup {
            data: &data,
            programs: &programs,
        };
        if let Err(error) = desktop::recover_runs(home, setup) {
            eprintln!("cannot recover the runs: {error}");
        }
        if let Err(error) = adopt_selection(home) {
            eprintln!("cannot carry the selected conversation over: {error}");
        }
        let (views, _) = watch::channel(view::read(home)?);
        let service = Self {
            data,
            programs,
            actions,
            reports,
            waiting: HashMap::new(),
            views,
        };
        Ok((service, received))
    }

    pub(crate) fn views(&self) -> watch::Receiver<LocalView> {
        self.views.subscribe()
    }

    fn setup(&self) -> Setup<'_> {
        Setup {
            data: &self.data,
            programs: &self.programs,
        }
    }

    pub(crate) fn advance(&mut self, home: &mut Coordinator) {
        let orders = desktop::prepare_runs(home, self.setup()).unwrap_or_else(|error| {
            eprintln!("cannot start the runs: {error}");
            Vec::new()
        });
        for mut order in orders {
            let mut actions = self.actions.clone();
            actions
                .arguments
                .extend(["--agent".to_owned(), order.task.clone()]);
            order.serve_actions(&actions);
            let reporter = Reporter {
                task: order.task.clone(),
                reports: self.reports.clone(),
            };
            thread::spawn(move || {
                let outcome = desktop::drive(&order, &reporter).map_err(|error| error.to_string());
                drop(
                    reporter
                        .reports
                        .send(Report::Done(reporter.task.clone(), outcome)),
                );
            });
        }
        match view::read(home) {
            Ok(latest) => {
                self.views.send_if_modified(|held| {
                    let changed = *held != latest;
                    *held = latest;
                    changed
                });
            }
            Err(error) => eprintln!("cannot read the view: {error}"),
        }
    }

    pub(crate) fn take(&mut self, home: &mut Coordinator, report: Report) {
        let recorded = match report {
            Report::Session(task, session) => desktop::note_session(home, &task, &session),
            Report::Ask(task, ask, answer) => {
                desktop::request_approval(home, &task, &ask).map(|ruled| match ruled {
                    Ruled::Waiting(approval) => {
                        self.waiting.entry(approval.id).or_default().push(Box::new(
                            move |allowed| {
                                answer.send(allowed).ok();
                            },
                        ));
                    }
                    ruled => {
                        answer.send(matches!(ruled, Ruled::Allowed)).ok();
                    }
                })
            }
            Report::Done(task, outcome) => {
                let prefix = format!("{task}/");
                self.waiting.retain(|id, _| !id.starts_with(&prefix));
                desktop::settle_run(home, self.setup(), &task, outcome)
            }
        };
        if let Err(error) = recorded {
            eprintln!("cannot record the run: {error}");
        }
    }

    pub(crate) fn handle(
        &mut self,
        home: &mut Coordinator,
        request: LocalRequest,
        reply: oneshot::Sender<LocalReply>,
    ) {
        let answered = match request {
            LocalRequest::Tool {
                agent,
                name,
                arguments,
            } => match tools::offered(home, &agent) {
                Ok(offered) if !offered.contains(&name) => {
                    refused(&format!("{name} is not offered to {agent}"))
                }
                Ok(_) if name == tools::APPROVAL => {
                    return self.request(home, &agent, &arguments, reply);
                }
                Ok(_) => tools::act(home, &agent, &name, arguments)
                    .map_or_else(|error| refused(&error), LocalReply::Output),
                Err(error) => refused(&error),
            },
            request => self.answer(home, request),
        };
        self.advance(home);
        reply.send(answered).ok();
    }

    fn request(
        &mut self,
        home: &mut Coordinator,
        agent: &str,
        arguments: &Value,
        reply: oneshot::Sender<LocalReply>,
    ) {
        let decided = |allowed: bool| LocalReply::Output(json!({ "allowed": allowed }));
        let Some(summary) = arguments["summary"].as_str() else {
            reply.send(refused(&"summary is missing")).ok();
            return;
        };
        let ask = Ask {
            tool: tools::APPROVAL.to_owned(),
            detail: summary.to_owned(),
        };
        match desktop::request_approval(home, agent, &ask) {
            Ok(Ruled::Waiting(approval)) => {
                self.waiting
                    .entry(approval.id)
                    .or_default()
                    .push(Box::new(move |allowed| {
                        reply.send(decided(allowed)).ok();
                    }));
                self.advance(home);
            }
            Ok(ruled) => {
                reply.send(decided(matches!(ruled, Ruled::Allowed))).ok();
            }
            Err(error) => {
                reply.send(refused(&error)).ok();
            }
        }
    }

    fn once(&mut self, home: &mut Coordinator, key: &str, request: LocalRequest) -> LocalReply {
        let key = format!("keyed/{key}");
        match home.records(Scope::Engine) {
            Ok(records) if records.iter().any(|record| record.key == key) => {
                return LocalReply::Done;
            }
            Ok(_) => {}
            Err(error) => return refused(&error),
        }
        let reply = self.answer(home, request);
        if !matches!(reply, LocalReply::Refused { .. }) {
            let applied = Record {
                scope: Scope::Engine,
                key,
                updated_at: 0,
                value: Value::Null,
            };
            if let Err(refusal) = home.commit_with(None, &[Change::Put(applied)]) {
                eprintln!("cannot note the applied request: {refusal:?}");
            }
        }
        reply
    }

    fn answer(&mut self, home: &mut Coordinator, request: LocalRequest) -> LocalReply {
        match request {
            LocalRequest::Tools { agent } => {
                tools::offered(home, &agent).map_or_else(|error| refused(&error), LocalReply::Tools)
            }
            LocalRequest::Tool { name, .. } => refused(&format!("{name} was not routed")),
            LocalRequest::Submit(command) => submit(home, &command),
            LocalRequest::Keyed { key, request } => self.once(home, &key, *request),
            LocalRequest::Select { target } => done(work::select(home, PRINCIPAL, target)),
            LocalRequest::Answer {
                task,
                question,
                answer,
            } => done(desktop::answer(home, &task, &question, &answer)),
            LocalRequest::Decide {
                card,
                update,
                answer,
            } => done(desktop::record_decision(home, &card, &update, &answer)),
            LocalRequest::Approve { approval, allow } => self.approve(home, &approval, allow),
            LocalRequest::Retry { task } => retry(home, &task),
            LocalRequest::ChooseLogin { agent, mode } => {
                done(desktop::choose_login(home, self.setup(), &agent, &mode))
            }
            LocalRequest::View | LocalRequest::Watch => view::read(home).map_or_else(
                |error| refused(&error),
                |view| LocalReply::View(Box::new(view)),
            ),
            request => settings::answer(home, request),
        }
    }

    fn approve(&mut self, home: &mut Coordinator, id: &str, allow: bool) -> LocalReply {
        let found = desktop::pending_approvals(home)
            .map(|pending| pending.into_iter().find(|approval| approval.id == id));
        let approval = match found {
            Ok(Some(approval)) => approval,
            Ok(None) => return refused(&"nothing waits on this approval"),
            Err(error) => return refused(&error),
        };
        match self.waiting.remove(id) {
            Some(waiters) => done(desktop::decide_approval(home, &approval, allow).map(
                |allowed| {
                    for waiter in waiters {
                        waiter(allowed);
                    }
                },
            )),
            None => done(desktop::decide_waiting(home, &approval, allow).map(drop)),
        }
    }
}

fn adopt_selection(home: &mut Coordinator) -> Result<(), String> {
    let failed = |error: ReplicaError| error.to_string();
    if work::selected(home, PRINCIPAL).map_err(failed)?.is_some() {
        return Ok(());
    }
    match work::selected(home, EARLIER_PRINCIPAL).map_err(failed)? {
        Some(target) => {
            work::select(home, PRINCIPAL, target).map_err(|refusal| format!("{refusal:?}"))
        }
        None => Ok(()),
    }
}

fn submit(home: &mut Coordinator, command: &Command) -> LocalReply {
    let receipt = match work::submit(home, PRINCIPAL, command) {
        Ok(Some(receipt)) => receipt,
        Ok(None) => return LocalReply::Done,
        Err(error) => return refused(&error),
    };
    let task = receipt.task.0;
    let queued = desktop::runs(home).and_then(|runs| {
        if runs.iter().any(|run| run.task == task) {
            Ok(())
        } else {
            desktop::queue_run(home, &task)
        }
    });
    queued.map_or_else(|error| refused(&error), |()| LocalReply::Accepted { task })
}

fn retry(home: &mut Coordinator, task: &str) -> LocalReply {
    let held = desktop::runs(home).map(|runs| {
        runs.into_iter()
            .find(|run| run.task == task)
            .map(|run| run.state)
    });
    match held {
        Ok(Some(RunState::Done | RunState::Failed)) => done(desktop::queue_run(home, task)),
        Ok(_) => refused(&"this task has no finished run to retry"),
        Err(error) => refused(&error),
    }
}
