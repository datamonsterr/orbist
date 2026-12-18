use std::path::PathBuf;

use orbist_protocol::{LocalReply, LocalRequest};

use super::Home;
use crate::autostart::{self, Platform};
use crate::sources::{GeneralChoice, GeneralSource, GeneralToggle, GeneralView};

pub(super) fn login_entry() -> Option<PathBuf> {
    orbist_trace::skip!("Pure lookup of this account's login entry path");
    let home = std::env::home_dir()?;
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
    autostart::entry(autostart::current(), &home, config.as_deref())
}

fn retention_days(keep_files: bool, keep_days: u32) -> Option<u32> {
    orbist_trace::skip!("Pure mapping of the saved choice to the sweep period");
    match (keep_files, keep_days) {
        (false, _) => Some(0),
        (true, 0) => None,
        (true, days) => Some(days),
    }
}

impl Home {
    pub fn sync_retention(&self) {
        orbist_trace::skip!("The headless service traces each swept copy");
        let (keep, days) = {
            let prefs = self.prefs.borrow();
            (prefs.keep_files, prefs.keep_days)
        };
        if retention_days(keep, days).is_none() {
            return;
        }
        if let Err(error) = self.apply_retention(keep, days) {
            orbist_trace::err!("Cannot apply working-file retention: {error}");
        }
    }

    fn apply_retention(&self, keep: bool, days: u32) -> Result<(), String> {
        orbist_trace::event!("desktop.copy_retention", "keep": keep, "days": days);
        match self.link.request(LocalRequest::SetCopyRetention {
            days: retention_days(keep, days),
        })? {
            LocalReply::Output(_) | LocalReply::Done => Ok(()),
            LocalReply::Refused { reason } => Err(reason),
            _ => Err(tr!("The Orbist service sent an unexpected reply").to_owned()),
        }
    }

    fn login_choice(&self, on: bool) -> Result<(), String> {
        orbist_trace::skip!("autostart::set traces the registration change");
        let platform = autostart::current();
        if !autostart::supported(platform) {
            return Err(tr!("Not available on Windows yet").to_owned());
        }
        let path = self
            .login_entry
            .as_deref()
            .ok_or_else(|| tr!("No home folder").to_owned())?;
        let executable = std::env::current_exe().map_err(|error| error.to_string())?;
        autostart::set(path, platform, &executable, on).map_err(|error| error.to_string())?;
        self.change(|prefs| prefs.start_at_login = on);
        Ok(())
    }
}

impl GeneralSource for Home {
    fn installed_desktop(&self) -> bool {
        orbist_trace::skip!("Only the installed desktop may request removal");
        self.installed_desktop
    }

    fn dictation_folder(&self) -> Option<PathBuf> {
        orbist_trace::skip!("Resolve the vault within the active desktop data directory");
        Some(self.folder.join("dictation"))
    }
    fn general(&self) -> GeneralView {
        orbist_trace::skip!("Pure read of saved choices and the login entry");
        let platform = autostart::current();
        let registered = self
            .login_entry
            .as_deref()
            .is_some_and(autostart::registered);
        let prefs = self.prefs.borrow();
        GeneralView {
            start_at_login: GeneralToggle {
                on: registered,
                unsupported: (!autostart::supported(platform))
                    .then(|| tr!("Not available on Windows yet").to_owned()),
            },
            notify: GeneralToggle {
                on: prefs.notify,
                unsupported: None,
            },
            show_in_dock: GeneralToggle {
                on: prefs.show_in_dock,
                unsupported: Some(if platform == Platform::MacOs {
                    tr!("Orbist cannot hide its dock icon yet").to_owned()
                } else {
                    tr!("Mac only").to_owned()
                }),
            },
            keep_files: prefs.keep_files,
            keep_days: prefs.keep_days,
        }
    }

    fn set_general(&self, choice: GeneralChoice) -> Result<(), String> {
        orbist_trace::event!("desktop.general_choice", "choice": format!("{choice:?}"));
        match choice {
            GeneralChoice::StartAtLogin(on) => self.login_choice(on),
            GeneralChoice::Notify(on) => {
                self.change(|prefs| prefs.notify = on);
                Ok(())
            }
            GeneralChoice::ShowInDock(_) => {
                Err(tr!("Orbist cannot hide its dock icon yet").to_owned())
            }
            GeneralChoice::KeepFiles(on) => {
                let days = self.prefs.borrow().keep_days;
                self.apply_retention(on, days)?;
                self.change(|prefs| prefs.keep_files = on);
                Ok(())
            }
            GeneralChoice::KeepDays(days) => {
                let keep = self.prefs.borrow().keep_files;
                self.apply_retention(keep, days)?;
                self.change(|prefs| prefs.keep_days = days);
                Ok(())
            }
        }
    }
}
