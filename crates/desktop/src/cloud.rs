use crate::pages::SettingsTab;
use crate::sources::SettingsSources;
use orbist_protocol::cloud::{
    ApprovedPlan, Capability, Change, CloudView, Destination, HistoryPage, HistoryQuery, Id,
    MovePlan, Preview, ProviderKind, Resource, RestoreRequest, SignInChoice,
};
use orbist_protocol::{LocalReply, LocalRequest};

#[derive(Default)]
pub struct Details {
    pub workspace: Option<String>,
    pub proof: Option<Id>,
    pub reference: bool,
    pub destinations: Vec<(ProviderKind, String)>,
    pub lists: Vec<(Resource, Vec<String>)>,
    pub samples: Vec<(Id, Sample)>,
    pub devices: Vec<(String, Id)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Account,
    SignIn(SignInChoice),
    Select(ProviderKind),
    Review(String),
    Enable,
    Retry,
    Recover,
    Confirm,
    Cancel,
    Advanced,
    Reset(Capability),
    List(Resource),
    Steps,
    Resume(Id),
}

#[derive(Clone, Debug, Default)]
pub struct State {
    pub selected: Option<ProviderKind>,
    pub plan: Option<Change<MovePlan>>,
    pub preview: Option<Change<Preview>>,
    pub account: bool,
    pub advanced: bool,
    pub list: Option<Resource>,
    pub history: Option<HistoryPage>,
    pub steps: bool,
    pub message: Option<&'static str>,
}

impl State {
    pub fn open(&mut self, tab: SettingsTab, sources: &dyn SettingsSources) {
        *self = Self::default();
        if let SettingsTab::DeviceHealth(index) | SettingsTab::MachineSetup(index) = tab
            && let Some(device) = device_id(sources, index)
            && let Ok(LocalReply::History(page)) =
                sources.cloud_request(LocalRequest::DeviceHistory(HistoryQuery {
                    device,
                    offset: 0,
                    limit: 20,
                }))
            && page.device == device
        {
            self.history = Some(page);
        }
    }
    fn receive(&mut self, request: LocalRequest, view: &CloudView, sources: &dyn SettingsSources) {
        match sources.cloud_request(request) {
            Ok(LocalReply::CloudPlan(plan)) => self.plan = Some(Change::new(view, plan)),
            Ok(LocalReply::RecoveryPreview(preview))
                if preview.workspace == view.workspace
                    && Some((preview.revision, preview.confirmed_at)) == view.sync.last =>
            {
                self.preview = Some(Change::new(view, preview))
            }
            Ok(LocalReply::Restored(_)) => self.message = Some(tr!("Workspace restored")),
            Ok(LocalReply::Pending(_)) => self.message = Some(tr!("Waiting for confirmation")),
            Ok(LocalReply::Identity(identity)) if identity.issuer.is_some() => {
                self.account = false;
                if self.selected == Some(ProviderKind::OrbistManaged) {
                    self.apply(&Action::Select(ProviderKind::OrbistManaged), sources);
                }
            }
            Ok(
                LocalReply::Cloud(_)
                | LocalReply::Migration(_)
                | LocalReply::Done
                | LocalReply::Sync(_)
                | LocalReply::Setup(_),
            ) => {
                self.selected = None;
                self.steps = false;
            }
            _ => self.message = Some(tr!("Request unavailable. Check access and try again.")),
        }
    }

    pub fn apply(&mut self, action: &Action, sources: &dyn SettingsSources) {
        self.message = None;
        let Some(view) = sources.cloud() else {
            self.message = Some(tr!("Service unavailable"));
            return;
        };
        let request = match action {
            Action::Cancel => {
                *self = Self::default();
                return;
            }
            Action::Account => {
                self.account = true;
                return;
            }
            Action::Advanced => {
                self.advanced = !self.advanced;
                return;
            }
            Action::List(resource) => {
                self.list = (self.list != Some(*resource)).then_some(*resource);
                return;
            }
            Action::Steps => {
                self.steps = true;
                return;
            }
            Action::Resume(id) => LocalRequest::ResumeSetup(Change::new(&view, *id)),
            Action::SignIn(choice) => LocalRequest::SignIn(Change::new(&view, choice.clone())),
            Action::Select(kind) => {
                *self = Self::default();
                if *kind == view.routes.primary.kind {
                    return;
                }
                self.selected = Some(*kind);
                if *kind == ProviderKind::OrbistManaged && view.identity.issuer.is_none() {
                    self.account = true;
                    return;
                }
                if ProviderKind::SELF_HOSTED.contains(kind)
                    && !sources
                        .cloud_details()
                        .destinations
                        .iter()
                        .any(|(k, _)| k == kind)
                {
                    return;
                }
                plan(&view, *kind, Id::default())
            }
            Action::Review(value) => {
                let Some(kind) = self.selected else { return };
                let Some(instance) = value.trim().parse().ok().and_then(|n| Id::new(n).ok()) else {
                    self.message = Some(tr!("Enter a valid destination ID."));
                    return;
                };
                plan(&view, kind, instance)
            }
            Action::Reset(capability) => {
                let mut routes = view.routes.clone();
                routes.overrides.remove(capability);
                self.plan = None;
                LocalRequest::PlanCloud(Change::new(&view, routes))
            }
            Action::Enable => {
                let Some(plan) = self.plan.take() else { return };
                LocalRequest::ApplyCloud(Change {
                    version: plan.version,
                    workspace: plan.workspace,
                    expected: plan.expected,
                    value: ApprovedPlan {
                        id: plan.value.id,
                        routes: plan.value.routes,
                    },
                })
            }
            Action::Retry => LocalRequest::RetrySync(Change::new(&view, view.sync.destination)),
            Action::Recover => {
                let Some(proof) = sources.cloud_details().proof else {
                    self.message = Some(tr!(
                        "Approve on a trusted device or unlock your recovery kit first."
                    ));
                    return;
                };
                let Some(copy) = view
                    .sync
                    .last
                    .and_then(|(revision, _)| Id::new(revision).ok())
                else {
                    return;
                };
                LocalRequest::PreviewRestore(Change::new(&view, RestoreRequest { copy, proof }))
            }
            Action::Confirm => {
                let Some(preview) = self.preview.take() else {
                    return;
                };
                LocalRequest::ConfirmRestore(Change {
                    version: preview.version,
                    workspace: preview.workspace,
                    expected: preview.expected,
                    value: preview.value.id,
                })
            }
        };
        self.receive(request, &view, sources);
    }
}

fn plan(view: &CloudView, kind: ProviderKind, instance: Id) -> LocalRequest {
    let mut routes = view.routes.clone();
    routes.primary = Destination { kind, instance };
    LocalRequest::PlanCloud(Change::new(view, routes))
}

pub fn device_id(sources: &dyn SettingsSources, index: usize) -> Option<Id> {
    let details = sources.cloud_details();
    if details.devices.is_empty() {
        return (index == 0).then(Id::default);
    }
    let board = sources.devices();
    let device = board.devices.get(index)?;
    details
        .devices
        .into_iter()
        .find_map(|(name, id)| (name == device.name).then_some(id))
}

pub struct Sample {
    pub connection: &'static str,
    pub revision: u64,
    pub memory_gb: u64,
    pub agents: u32,
    pub builds: u32,
    pub sign_in: bool,
}
