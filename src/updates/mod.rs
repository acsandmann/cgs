//! Updates an app from its GitHub releases, through Homebrew.
//!
//! [`Updates`] runs one [`Operation`] at a time and reports each [`Status`]. [`Schedule`] decides
//! when to do so without being asked. `cgs::ui::updates` has the matching controls.
//!
//! Errors are sentences to show the user. Operations block, so run them off the main thread.
mod homebrew;
mod release;
mod schedule;

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

pub use homebrew::{Homebrew, Progress};
pub use release::Release;
pub use schedule::{Automatic, Next, Outcome, Schedule, Task, idle_time};

use crate::service::Service;

pub type Result<T> = std::result::Result<T, String>;

/// Where an app is published, and how it restarts.
#[derive(Clone, Copy, Debug)]
pub struct App {
    pub name: &'static str,
    /// The running version, such as `env!("CARGO_PKG_VERSION")`.
    pub version: &'static str,
    /// The GitHub `owner/name`.
    pub repository: &'static str,
    /// The release's file that Homebrew downloads, with `{version}` in its name.
    pub archive: &'static str,
    /// The Homebrew `owner/tap/name`.
    pub formula: &'static str,
    /// The executable's path within the formula's installation.
    pub executable: &'static str,
    pub service: Service,
    /// Arguments that make the executable restart its service.
    pub restart: &'static [&'static str],
}

impl App {
    /// The path to a Homebrew executable that survives upgrades.
    pub fn stable_executable(&self, path: &Path) -> Option<PathBuf> {
        let homebrew = Homebrew::containing(&path.canonicalize().ok()?, self.formula)?;
        Some(homebrew.opt().join(self.executable)).filter(|path| path.is_file())
    }

    /// The page that describes a release.
    pub fn release_page(&self, version: &str) -> String {
        format!("https://github.com/{}/releases/tag/v{version}", self.repository)
    }
}

#[derive(Clone, Debug)]
pub enum Operation {
    Check,
    Download(Release),
    Install(Release),
    Restart,
}

#[derive(Clone, Debug)]
pub enum Status {
    Checking,
    Current,
    Available {
        release: Release,
        /// Whether this copy of the app came from Homebrew.
        installable: bool,
    },
    Updating(String, Progress),
    /// Installed; the running copy is still the old one.
    Ready {
        version: String,
        can_restart: bool,
    },
    Restarting,
    Failed(String),
}

impl Status {
    /// Whether the operation continues after this report.
    pub fn is_busy(&self) -> bool {
        matches!(self, Self::Checking | Self::Updating(..) | Self::Restarting)
    }
}

/// The running copy of an app.
pub struct Updates {
    app: App,
    executable: Option<PathBuf>,
    homebrew: Option<Homebrew>,
}

impl Updates {
    /// Create this at launch. Upgrades repoint Homebrew's links, so resolving them later would
    /// name a version that is not running.
    pub fn new(app: App) -> Self {
        let executable = std::env::current_exe().and_then(|path| path.canonicalize()).ok();
        let homebrew = executable
            .as_deref()
            .and_then(|path| Homebrew::containing(path, app.formula))
            .filter(Homebrew::is_release);
        Self { app, executable, homebrew }
    }

    pub fn app(&self) -> &App { &self.app }

    /// The running executable, with links resolved.
    pub fn executable(&self) -> Option<&Path> { self.executable.as_deref() }

    /// The Homebrew release that is running.
    pub fn homebrew(&self) -> Option<&Homebrew> { self.homebrew.as_ref() }

    /// An installed update that starts with the app's next launch.
    pub fn ready(&self) -> Option<Status> {
        Some(Status::Ready {
            version: self.homebrew()?.pending()?,
            can_restart: self.app.service.is_current(),
        })
    }

    /// Runs `operation` on its own thread, reporting there until it settles.
    pub fn start(&'static self, operation: Operation, report: impl Fn(Status) + Send + 'static) {
        std::thread::spawn(move || {
            report(self.run(operation, &report).unwrap_or_else(Status::Failed));
        });
    }

    pub fn run(&self, operation: Operation, report: &dyn Fn(Status)) -> Result<Status> {
        let homebrew = || {
            let missing = || format!("{} wasn’t installed with Homebrew.", self.app.name);
            self.homebrew().ok_or_else(missing)
        };
        match operation {
            Operation::Check => {
                report(Status::Checking);
                let release = Release::latest(self.app.repository, self.app.archive)?;
                let pending = self.homebrew().and_then(Homebrew::pending);
                if release.is_newer_than(pending.as_deref().unwrap_or(self.app.version)) {
                    return Ok(Status::Available {
                        release,
                        installable: self.homebrew().is_some(),
                    });
                }
                Ok(self.ready().unwrap_or(Status::Current))
            }
            Operation::Download(release) => {
                homebrew()?.fetch(&release)?;
                Ok(Status::Available { release, installable: true })
            }
            Operation::Install(release) => {
                homebrew()?.upgrade(&release, |progress| {
                    report(Status::Updating(release.version.clone(), progress));
                })?;
                self.ready().ok_or_else(|| "The update is no longer installed.".into())
            }
            Operation::Restart => {
                report(Status::Restarting);
                self.restart().map(|()| Status::Restarting)
            }
        }
    }

    /// The new version restarts the service, so that it can also update the definition.
    /// Success normally ends this process.
    fn restart(&self) -> Result<()> {
        let executable = match &self.homebrew {
            Some(homebrew) => homebrew.opt().join(self.app.executable),
            None => self.executable.clone().ok_or("Couldn’t find the app.")?,
        };
        let output = Command::new(executable)
            .args(self.app.restart)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            // Outlive the service, whose process group launchd ends with it.
            .process_group(0)
            .output()
            .map_err(|error| error.to_string())?;
        if output.status.success() {
            return Ok(());
        }
        Err(String::from_utf8_lossy(&output.stderr).trim().to_owned())
    }
}
