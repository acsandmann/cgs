//! Installing a formula's updates.
use std::fs::{self, File};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use super::{Release, Result};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Progress {
    Preparing,
    /// The fraction received so far.
    Downloading(f64),
    Installing,
}

/// One installed version of a Homebrew formula.
///
/// Homebrew's `opt` link is the only update state: an update is pending whenever the link names
/// another version than this one, whoever installed it.
pub struct Homebrew {
    formula: &'static str,
    prefix: PathBuf,
    keg: String,
    cache: PathBuf,
}

impl Homebrew {
    /// The installation of `formula`, such as `owner/tap/name`, that contains `executable`.
    /// Resolve links in the path first.
    pub fn containing(executable: &Path, formula: &'static str) -> Option<Self> {
        let cellar = executable.ancestors().find(|dir| dir.ends_with("Cellar"))?;
        let mut parts = executable.strip_prefix(cellar).ok()?.iter();
        (parts.next()? == name(formula)).then_some(())?;
        let cache = std::env::var_os("HOMEBREW_CACHE").map(PathBuf::from);
        Some(Self {
            formula,
            prefix: cellar.parent()?.to_owned(),
            keg: parts.next()?.to_str()?.to_owned(),
            cache: cache.or_else(|| Some(std::env::home_dir()?.join("Library/Caches/Homebrew")))?,
        })
    }

    /// Whether this is a release, rather than a build of the formula's latest source.
    pub fn is_release(&self) -> bool { !self.keg.starts_with("HEAD") }

    /// The link to whichever version is current, which survives upgrades.
    pub fn opt(&self) -> PathBuf { self.prefix.join("opt").join(name(self.formula)) }

    /// The version that is installed in place of this one.
    pub fn pending(&self) -> Option<String> {
        let current = fs::read_link(self.opt()).ok()?;
        let keg = current.file_name()?.to_str()?;
        // `1.2.3_1` is the formula's first revision of 1.2.3.
        (keg != self.keg).then(|| keg.split('_').next().unwrap_or(keg).to_owned())
    }

    /// Download `release`, so that installing it later is quick.
    pub fn fetch(&self, release: &Release) -> Result<()> {
        self.brew("fetch", release, || {}, || self.has_fetched(release))
    }

    /// Install `release` beside this version, which stays on disk while it runs.
    pub fn upgrade(&self, release: &Release, report: impl Fn(Progress)) -> Result<()> {
        report(Progress::Preparing);
        let started = SystemTime::now();
        let mut fetched = self.has_fetched(release);
        let poll = || match self.partial_download(started) {
            Some(bytes) => {
                fetched = true;
                if let Some(size) = release.size {
                    report(Progress::Downloading((bytes as f64 / size as f64).min(1.0)));
                }
            }
            None if fetched => report(Progress::Installing),
            None => {}
        };
        self.brew("upgrade", release, poll, || {
            self.pending().is_some_and(|installed| !release.is_newer_than(&installed))
        })
    }

    fn has_fetched(&self, release: &Release) -> bool {
        let archive = format!("{}--{}.", name(self.formula), release.version);
        // A link here outlives the download it names.
        fs::read_dir(&self.cache).is_ok_and(|entries| {
            entries.flatten().any(|entry| {
                entry.file_name().to_string_lossy().starts_with(&archive) && entry.path().exists()
            })
        })
    }

    /// Bytes received of a download that Homebrew is still writing.
    fn partial_download(&self, since: SystemTime) -> Option<u64> {
        fs::read_dir(self.cache.join("downloads"))
            .ok()?
            .flatten()
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "incomplete"))
            .filter_map(|entry| entry.metadata().ok())
            .filter(|file| file.modified().is_ok_and(|modified| modified >= since))
            .map(|file| file.len())
            .max()
    }

    /// Run a command on the formula. `done` decides whether it worked, since Homebrew can
    /// succeed without the new version, and fail after installing it.
    fn brew(
        &self,
        command: &str,
        release: &Release,
        poll: impl FnMut(),
        done: impl Fn() -> bool,
    ) -> Result<()> {
        let log = format!("{}-update-{}.log", name(self.formula), std::process::id());
        let log = std::env::temp_dir().join(log);
        let finished = self.spawn(command, &log, poll);
        let output = fs::read_to_string(&log).unwrap_or_default();
        let _ = fs::remove_file(&log);
        if done() {
            return Ok(());
        }
        tracing::warn!(command, ?finished, %output, "Homebrew did not provide the update");
        if finished.map_err(|error| format!("Couldn’t run Homebrew: {error}"))? {
            return Err(format!(
                "Homebrew doesn’t have version {} yet. Try again in a few minutes.",
                release.version
            ));
        }
        let error = output.lines().rev().find_map(|line| line.strip_prefix("Error: "));
        Err(error.unwrap_or("Homebrew couldn’t install the update.").to_owned())
    }

    /// Homebrew writes to a file from its own process group, so that it finishes even if this
    /// process does not.
    fn spawn(&self, command: &str, log: &Path, mut poll: impl FnMut()) -> std::io::Result<bool> {
        let output = File::create(log)?;
        let mut child = Command::new("/bin/sh")
            // The release may be newer than Homebrew's copy of the formula. Another tap
            // failing to update does not matter here.
            .args(["-c", "\"$0\" update; exec \"$0\" \"$1\" --formula \"$2\""])
            .arg(self.prefix.join("bin/brew"))
            .args([command, self.formula])
            .env("HOMEBREW_NO_AUTO_UPDATE", "1")
            .env("HOMEBREW_NO_COLOR", "1")
            .env("HOMEBREW_NO_ENV_HINTS", "1")
            .env("HOMEBREW_NO_INSTALL_CLEANUP", "1")
            .stdin(Stdio::null())
            .stdout(output.try_clone()?)
            .stderr(output)
            .process_group(0)
            .spawn()?;
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(status.success());
            }
            poll();
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn name(formula: &str) -> &str { formula.rsplit('/').next().unwrap_or(formula) }

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    fn release(version: &str) -> Release {
        Release {
            version: version.into(),
            size: Some(200),
        }
    }

    #[test]
    fn an_upgrade_reports_progress_and_trusts_the_linked_version() {
        let dir = tempfile::tempdir().unwrap();
        let prefix = dir.path().to_owned();
        for path in [
            "bin",
            "opt",
            "downloads",
            "Cellar/app/1.0_1",
            "Cellar/app/1.1_2",
        ] {
            fs::create_dir_all(prefix.join(path)).unwrap();
        }
        let running = prefix.join("Cellar/app/1.0_1/App.app/Contents/MacOS/app");
        let mut brew = Homebrew::containing(&running, "owner/tap/app").unwrap();
        brew.cache = prefix.clone();
        assert!(brew.is_release());
        assert!(Homebrew::containing(&running, "owner/tap/other").is_none());
        assert!(Homebrew::containing(Path::new("/src/target/debug/app"), "app").is_none());

        symlink("../Cellar/app/1.0_1", brew.opt()).unwrap();
        assert_eq!(brew.pending(), None);

        let script = |body: &str| {
            let path = prefix.join("bin/brew");
            let body = format!("cd '{}'\n[ $1 = update ] && exit 1\n{body}", prefix.display());
            fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        };
        let release = release("1.1");
        script("echo 'Error: app is pinned' >&2; exit 1");
        assert_eq!(brew.upgrade(&release, |_| {}).unwrap_err(), "app is pinned");
        script("exit 0");
        assert!(brew.fetch(&release).unwrap_err().contains("doesn’t have version 1.1 yet"));
        script("touch app--1.1.tar.gz");
        assert_eq!(brew.fetch(&release), Ok(()));
        fs::remove_file(prefix.join("app--1.1.tar.gz")).unwrap();

        script(
            "head -c 100 /dev/zero > downloads/a.incomplete; sleep 0.4
             rm downloads/a.incomplete; sleep 0.4
             ln -sfn ../Cellar/app/1.1_2 opt/app; exit 1",
        );
        let reported = RefCell::new(Vec::new());
        assert_eq!(
            brew.upgrade(&release, |step| reported.borrow_mut().push(step)),
            Ok(())
        );
        assert_eq!(brew.pending().as_deref(), Some("1.1"));
        let mut reported = reported.into_inner();
        reported.dedup();
        assert_eq!(reported, [
            Progress::Preparing,
            Progress::Downloading(0.5),
            Progress::Installing
        ]);
    }
}
