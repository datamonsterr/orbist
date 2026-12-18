use orbist_engine::execution::{
    Scrubbed, Scrubber,
    disclosure::{
        self, Answer, Channel, Outbound, Preview, PreviewStore, Settings, USAGE_DESTINATION,
        UsageLog,
    },
};
use secrecy::SecretString;
use serde_json::{Map, Value};

use crate::card::mask;
use crate::sources::SharingPreview;

#[derive(Default)]
struct MemoryPreviewStore {
    next: u64,
}

impl PreviewStore for MemoryPreviewStore {
    fn save(&mut self, _body: &Scrubbed) -> Option<u64> {
        orbist_trace::skip!("In-memory preview ID counter for diagnostic sharing");
        self.next = self.next.saturating_add(1);
        Some(self.next)
    }
}

struct Pending {
    preview: Preview,
    consent_settings: Settings,
    view: SharingPreview,
}

pub(crate) struct State {
    settings: Settings,
    secrets: Vec<SecretString>,
    scrubber: Scrubber,
    previews: MemoryPreviewStore,
    pending: Option<Pending>,
    sink: Box<dyn Outbound>,
    sent: u32,
    pub freeze_running: bool,
    pub freeze_status: String,
    pub corpus_status: String,
}

fn build_scrubber(secrets: &[SecretString]) -> Scrubber {
    orbist_trace::skip!("Pure construction of the Aho-Corasick secret scrubber");
    Scrubber::new(secrets.iter().cloned())
        .or_else(|_| Scrubber::new(std::iter::empty()))
        .unwrap_or_else(|error| unreachable!("empty scrubber cannot fail: {error}"))
}

impl State {
    pub(crate) fn new(reporting: bool, directory: &std::path::Path) -> Self {
        orbist_trace::skip!("Initializes diagnostic sharing state from saved preference");
        let mut settings = Settings::default();
        if reporting {
            settings.enable(Channel::Usage, USAGE_DESTINATION);
        }
        Self {
            settings,
            secrets: Vec::new(),
            scrubber: build_scrubber(&[]),
            previews: MemoryPreviewStore::default(),
            pending: None,
            sink: Box::new(UsageLog(directory.to_owned())),
            sent: 0,
            freeze_running: false,
            freeze_status: String::new(),
            corpus_status: String::new(),
        }
    }

    pub(crate) fn set_sink(&mut self, sink: Box<dyn Outbound>) {
        orbist_trace::skip!("Replaces the diagnostic outbound sink");
        self.sink = sink;
    }

    pub(crate) fn register_secret(&mut self, secret: SecretString) {
        orbist_trace::skip!("Registers a secret value with the diagnostic scrubber");
        self.secrets.push(secret);
        self.scrubber = build_scrubber(&self.secrets);
    }

    pub(crate) fn request_reporting(
        &mut self,
        on: bool,
        account: &str,
        provider: &str,
        tokens: u64,
        time: u64,
    ) -> bool {
        if !on {
            self.settings.disable(Channel::Usage);
            self.pending = None;
            orbist_trace::event!("diagnostics.sharing_disabled");
            return false;
        }
        let mut consent_settings = Settings::default();
        consent_settings.enable(Channel::Usage, USAGE_DESTINATION);
        let fields = Map::from_iter([
            ("account".to_owned(), Value::from(mask(account))),
            ("provider".to_owned(), Value::from(mask(provider))),
            ("tokens".to_owned(), Value::from(tokens)),
            ("time".to_owned(), Value::from(time)),
        ]);
        let Some(report) =
            disclosure::prepare(&self.scrubber, &consent_settings, Channel::Usage, &fields)
        else {
            orbist_trace::event!("diagnostics.preview_failed");
            return false;
        };
        let Ok(preview) = disclosure::preview(report, &mut self.previews) else {
            orbist_trace::event!("diagnostics.preview_failed");
            return false;
        };
        let payload = preview.body().value().to_string();
        let view = SharingPreview {
            destination: USAGE_DESTINATION.to_owned(),
            payload,
            never_included: "your work, paths or keys".to_owned(),
            disclosures: vec![
                (
                    "Usage".to_owned(),
                    format!("{USAGE_DESTINATION} · pending approval"),
                ),
                ("Audit".to_owned(), "off · no destination".to_owned()),
                ("Feedback".to_owned(), "off · requires preview".to_owned()),
                (
                    "Push".to_owned(),
                    "off · sealed per paired phone".to_owned(),
                ),
            ],
        };
        self.pending = Some(Pending {
            preview,
            consent_settings,
            view,
        });
        orbist_trace::event!("diagnostics.sharing_previewed");
        false
    }

    #[must_use]
    pub(crate) fn preview(&self) -> Option<SharingPreview> {
        orbist_trace::skip!("Pure read of the current sharing preview");
        self.pending.as_ref().map(|pending| pending.view.clone())
    }

    pub(crate) fn decline(&mut self) -> bool {
        if let Some(pending) = self.pending.take() {
            let _declined = disclosure::submit(
                pending.preview,
                Some(Answer::Decline),
                &pending.consent_settings,
                self.sink.as_mut(),
            );
        }
        self.settings.disable(Channel::Usage);
        orbist_trace::event!("diagnostics.sharing_declined");
        false
    }

    pub(crate) fn approve(&mut self) -> bool {
        let Some(pending) = self.pending.take() else {
            orbist_trace::event!("diagnostics.sharing_approve_without_preview");
            return false;
        };
        let id = pending.preview.id();
        let delivered = disclosure::submit(
            pending.preview,
            Some(Answer::Approve(id)),
            &pending.consent_settings,
            self.sink.as_mut(),
        )
        .is_ok();
        if delivered {
            self.settings.enable(Channel::Usage, USAGE_DESTINATION);
            self.sent = self.sent.saturating_add(1);
            orbist_trace::event!("diagnostics.sharing_approved", "sent": self.sent);
            true
        } else {
            orbist_trace::event!("diagnostics.sharing_withheld");
            false
        }
    }

    pub(crate) fn send_usage(
        &mut self,
        account: &str,
        provider: &str,
        tokens: u64,
        time: u64,
    ) -> bool {
        let fields = Map::from_iter([
            ("account".to_owned(), Value::from(mask(account))),
            ("provider".to_owned(), Value::from(mask(provider))),
            ("tokens".to_owned(), Value::from(tokens)),
            ("time".to_owned(), Value::from(time)),
        ]);
        let Some(report) =
            disclosure::prepare(&self.scrubber, &self.settings, Channel::Usage, &fields)
        else {
            orbist_trace::skip!("Usage reporting is disabled; nothing is prepared or sent");
            return false;
        };
        if disclosure::deliver(report, &self.settings, self.sink.as_mut()).is_ok() {
            self.sent = self.sent.saturating_add(1);
            orbist_trace::event!("diagnostics.usage_sent", "sent": self.sent);
            true
        } else {
            orbist_trace::event!("diagnostics.usage_withheld");
            false
        }
    }
}

#[must_use]
pub(crate) fn format_duration(ms: u64) -> String {
    orbist_trace::skip!("Pure millisecond duration formatter for Observe trace rows");
    if ms == 0 {
        return String::new();
    }
    if ms < 1_000 {
        return format!("{ms}ms");
    }
    let seconds = ms / 1_000;
    if seconds < 60 {
        return format!("{seconds}s");
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return format!("{minutes}m {:02}s", seconds % 60);
    }
    let hours = minutes / 60;
    format!("{hours}h {:02}m", minutes % 60)
}

#[must_use]
pub(crate) fn format_call_cost(tokens: u64, duration_ms: u64) -> String {
    orbist_trace::skip!("Pure per-call token and timing formatter for Observe call rows");
    let duration = format_duration(duration_ms);
    match (tokens > 0, !duration.is_empty()) {
        (true, true) => format!("{tokens} tok · {duration}"),
        (true, false) => format!("{tokens} tok"),
        (false, true) => duration,
        (false, false) => String::new(),
    }
}
