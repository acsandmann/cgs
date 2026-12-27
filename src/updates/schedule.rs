//! Automatic updates, without a thread or a timer of their own.
use std::time::Duration;

use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType};

use super::{Operation, Progress, Release, Result, Status, Updates};

const FIRST_CHECK: Duration = Duration::from_secs(30);
const CHECK: Duration = Duration::from_secs(6 * 60 * 60);
const RETRY: Duration = Duration::from_secs(60 * 60);
const IDLE_CHECK: Duration = Duration::from_secs(60);
/// How long the Mac must be unused before the app restarts on its own.
const IDLE: Duration = Duration::from_secs(5 * 60);

/// What to do without asking. Each step needs the one before it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Automatic {
    pub download: bool,
    pub install: bool,
    /// Restart after an update, once the Mac is idle.
    pub restart: bool,
}

impl Automatic {
    /// Only the steps that this copy of the app can take.
    pub fn supported(self, updates: &Updates) -> Self {
        let download = self.download && updates.homebrew().is_some();
        let install = self.install && download;
        let restart = self.restart && install && updates.app().service.is_current();
        Self { download, install, restart }
    }
}

/// Work for another thread. Give the result to [`Schedule::finish`].
#[derive(Clone, Debug)]
pub enum Task {
    /// Look for a release, then download it or also install it.
    Update { install: bool },
    /// Install a downloaded release, then restart if the app can.
    Install(Release),
    Restart,
}

pub enum Outcome {
    /// Nothing newer, or it was already installed.
    Nothing,
    Downloaded(Release),
    Installed,
}

impl Task {
    pub fn run(self, updates: &Updates) -> Result<Outcome> {
        let run = |operation| updates.run(operation, &|_| {});
        match self {
            Self::Update { install } => {
                let Status::Available { release, .. } = run(Operation::Check)? else {
                    return Ok(Outcome::Nothing);
                };
                tracing::info!(version = release.version, install, "Downloading update");
                if install {
                    run(Operation::Install(release))?;
                    return Ok(Outcome::Installed);
                }
                run(Operation::Download(release.clone()))?;
                Ok(Outcome::Downloaded(release))
            }
            Self::Install(release) => {
                run(Operation::Install(release))?;
                if updates.app().service.is_current() {
                    run(Operation::Restart)?;
                }
                Ok(Outcome::Installed)
            }
            Self::Restart => run(Operation::Restart).map(|_| Outcome::Nothing),
        }
    }
}

pub enum Next {
    /// Call [`Schedule::tick`] after this long, which is `Duration::MAX` for never.
    Wait(Duration),
    Run(Task),
}

/// Decides what automatic updates do next. The app owns one timer, which it sets whenever a
/// method returns a delay.
#[derive(Default)]
pub struct Schedule {
    automatic: Automatic,
    busy: bool,
    /// Downloaded, but not installed.
    release: Option<Release>,
    /// The user chose to install that release, or doing so failed.
    requested: Option<Status>,
    /// This process installed an update. One that was already installed never restarts the
    /// app, so a service that keeps launching an old copy cannot loop.
    installed: bool,
}

impl Schedule {
    /// Change what happens automatically. Returns when to tick, unless that is unchanged.
    pub fn allow(&mut self, automatic: Automatic) -> Option<Duration> {
        if std::mem::replace(&mut self.automatic, automatic) == automatic {
            return None;
        }
        match automatic.download {
            false => Some(Duration::MAX),
            true => (!self.busy).then_some(FIRST_CHECK),
        }
    }

    /// An update waiting to be installed. [`Updates::ready`] reports installed ones.
    pub fn status(&self) -> Option<Status> {
        self.requested.clone().or_else(|| {
            let release = self.release.clone()?;
            Some(Status::Available { release, installable: true })
        })
    }

    /// `idle` is how long the Mac has been unused, from [`idle_time`].
    pub fn tick(&mut self, idle: Duration) -> Next {
        if self.busy {
            return Next::Wait(CHECK);
        }
        let restart = self.installed && self.automatic.restart;
        if restart && idle < IDLE {
            return Next::Wait(IDLE_CHECK);
        }
        self.busy = true;
        Next::Run(match restart {
            true => Task::Restart,
            false => Task::Update { install: self.automatic.install },
        })
    }

    /// The user chose to continue: restart into an installed update, or install one.
    pub fn proceed(&mut self, updates: &Updates) -> Option<Task> {
        if updates.ready().is_some() {
            return Some(Task::Restart);
        }
        let release = self.release.clone().filter(|_| !self.busy)?;
        self.busy = true;
        self.requested = Some(Status::Updating(
            release.version.clone(),
            Progress::Installing,
        ));
        Some(Task::Install(release))
    }

    /// Take a task's result. Returns when to tick.
    pub fn finish(&mut self, result: Result<Outcome>) -> Duration {
        self.busy = false;
        let requested = matches!(self.requested.take(), Some(Status::Updating(..)));
        let mut next = CHECK;
        match result {
            Ok(Outcome::Nothing) => self.release = None,
            Ok(Outcome::Downloaded(release)) => self.release = Some(release),
            Ok(Outcome::Installed) => {
                self.release = None;
                self.installed = true;
                if self.automatic.restart {
                    next = IDLE_CHECK;
                }
            }
            Err(error) => {
                tracing::warn!(%error, "Update failed");
                if requested {
                    self.requested = Some(Status::Failed(error));
                }
                next = RETRY;
            }
        }
        if self.automatic.download { next } else { Duration::MAX }
    }
}

/// How long since the last key press, click or pointer movement.
pub fn idle_time() -> Duration {
    // `kCGAnyInputEventType`
    let any = CGEventType(u32::MAX);
    let state = CGEventSourceStateID::HIDSystemState;
    Duration::try_from_secs_f64(CGEventSource::seconds_since_last_event_type(state, any))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Automatic = Automatic {
        download: true,
        install: true,
        restart: true,
    };

    fn release() -> Release {
        Release {
            version: "9.0.0".into(),
            size: None,
        }
    }

    #[test]
    fn a_download_is_offered_until_it_is_installed() {
        let mut schedule = Schedule::default();
        assert_eq!(schedule.allow(Automatic { download: true, ..Default::default() }), Some(FIRST_CHECK));
        assert!(matches!(
            schedule.tick(IDLE),
            Next::Run(Task::Update { install: false })
        ));
        assert_eq!(schedule.finish(Ok(Outcome::Downloaded(release()))), CHECK);
        assert!(matches!(schedule.status(), Some(Status::Available { .. })));

        schedule.requested = Some(Status::Updating("9.0.0".into(), Progress::Installing));
        assert_eq!(schedule.finish(Err("offline".into())), RETRY);
        assert!(matches!(schedule.status(), Some(Status::Failed(_))));
        assert!(schedule.release.is_some(), "the user can try again");

        assert_eq!(schedule.finish(Ok(Outcome::Installed)), CHECK);
        assert!(schedule.status().is_none(), "Homebrew reports it from here");
    }

    #[test]
    fn restarts_wait_for_an_update_from_this_process_and_an_idle_mac() {
        let mut schedule = Schedule::default();
        assert_eq!(schedule.allow(ALL), Some(FIRST_CHECK));
        assert_eq!(schedule.allow(ALL), None, "unchanged");
        assert!(matches!(
            schedule.tick(IDLE),
            Next::Run(Task::Update { install: true })
        ));
        assert!(matches!(schedule.tick(IDLE), Next::Wait(_)), "one task at a time");
        assert_eq!(schedule.finish(Ok(Outcome::Nothing)), CHECK);
        assert!(
            matches!(schedule.tick(IDLE), Next::Run(Task::Update { .. })),
            "nothing new to restart into"
        );
        assert_eq!(schedule.finish(Ok(Outcome::Installed)), IDLE_CHECK);
        assert!(matches!(schedule.tick(Duration::ZERO), Next::Wait(IDLE_CHECK)));
        assert!(matches!(schedule.tick(IDLE), Next::Run(Task::Restart)));
        assert_eq!(schedule.finish(Err("launchd said no".into())), RETRY);
        assert_eq!(schedule.allow(Automatic::default()), Some(Duration::MAX));
    }
}
