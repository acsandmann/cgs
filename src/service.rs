//! Runs an app as a launchd service of the current user.
//!
//! The approach comes from <https://github.com/koekeishiya/yabai/blob/master/src/misc/service.h>.
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use std::{env, fs, io};

/// A service, named by its launchd label.
#[derive(Clone, Copy, Debug)]
pub struct Service(pub &'static str);

/// How launchd runs a service: at login, in the user's desktop session, and again after a crash.
#[derive(Clone, Debug)]
pub struct Definition {
    pub program: PathBuf,
    pub environment: Vec<(&'static str, String)>,
    pub stdout: PathBuf,
    pub stderr: PathBuf,
    /// The scheduling priority, from -20 for the highest to 20.
    pub nice: i32,
}

impl Service {
    /// Whether launchd started this process, or the one that launched it, as this service.
    pub fn is_current(&self) -> bool {
        env::var_os("XPC_SERVICE_NAME").is_some_and(|name| name == self.0)
    }

    pub fn install(&self, definition: &Definition) -> io::Result<()> {
        let path = self.path()?;
        if path.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!("service file '{}' is already installed", path.display()),
            ));
        }
        write(&path, &definition.plist(self.0)?)
    }

    pub fn uninstall(&self) -> io::Result<()> {
        let path = self.installed_path()?;
        if self.is_loaded()? {
            return Err(io::Error::other("the service is still running; stop it first"));
        }
        fs::remove_file(path)
    }

    /// Start the service, installing or updating its definition first. Without a definition,
    /// an installed service starts as it is.
    pub fn start(&self, definition: io::Result<Definition>) -> io::Result<()> {
        self.launch(definition, false)
    }

    /// Like `start`, for an installed service, and replaces the running process.
    pub fn restart(&self, definition: io::Result<Definition>) -> io::Result<()> {
        self.installed_path()?;
        self.launch(definition, true)
    }

    /// Stop the service, now and at login.
    pub fn stop(&self) -> io::Result<()> {
        self.installed_path()?;
        if self.is_loaded()? {
            self.unload()?;
        }
        launchctl(&["disable", &self.target()])
    }

    fn launch(&self, definition: io::Result<Definition>, restart: bool) -> io::Result<()> {
        let path = self.path()?;
        let mut loaded = self.is_loaded()?;
        let update = match definition {
            Ok(definition) => outdated(&path, &definition.plist(self.0)?)?,
            Err(_) if path.is_file() => None,
            Err(error) => return Err(error),
        };
        if let Some(contents) = update {
            // Keep the old definition if this fails, so a retry still detects the update.
            if loaded {
                self.unload()?;
                loaded = false;
            }
            write(&path, &contents)?;
        }
        let target = self.target();
        if !loaded {
            launchctl(&["enable", &target])?;
            launchctl(&["bootstrap", &domain(), utf8(&path)?])?;
        }
        match restart && loaded {
            true => launchctl(&["kickstart", "-k", &target]),
            false => launchctl(&["kickstart", &target]),
        }
    }

    fn is_loaded(&self) -> io::Result<bool> {
        let target = self.target();
        let status = Command::new("/bin/launchctl")
            .args(["print", &target])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        match status.code() {
            Some(0) => Ok(true),    // Includes a loaded job whose process is stopped.
            Some(113) => Ok(false), // launchctl: could not find service.
            _ => Err(io::Error::other(format!("launchctl print {target} failed ({status})"))),
        }
    }

    fn unload(&self) -> io::Result<()> {
        let target = self.target();
        launchctl(&["bootout", &target])?;
        let deadline = Instant::now() + Duration::from_secs(3);
        while self.is_loaded()? {
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    format!("{target} is still loaded"),
                ));
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        Ok(())
    }

    fn target(&self) -> String { format!("{}/{}", domain(), self.0) }

    fn path(&self) -> io::Result<PathBuf> {
        let home = env::var_os("HOME").ok_or_else(|| io::Error::other("HOME not set"))?;
        Ok(Path::new(&home).join(format!("Library/LaunchAgents/{}.plist", self.0)))
    }

    fn installed_path(&self) -> io::Result<PathBuf> {
        let path = self.path()?;
        if path.is_file() {
            return Ok(path);
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("service file '{}' is not installed", path.display()),
        ))
    }
}

impl Definition {
    fn plist(&self, label: &str) -> io::Result<String> {
        let mut environment = String::new();
        for (name, value) in &self.environment {
            let (name, value) = (escape(name)?, escape(value)?);
            environment += &format!(
                "        <key>{name}</key>\n        <string>{value}</string>\n"
            );
        }
        Ok(format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{label}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{program}</string>
    </array>
    <key>EnvironmentVariables</key>
    <dict>
{environment}    </dict>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
        <key>Crashed</key>
        <true/>
    </dict>
    <key>StandardOutPath</key>
    <string>{stdout}</string>
    <key>StandardErrorPath</key>
    <string>{stderr}</string>
    <key>ProcessType</key>
    <string>Interactive</string>
    <key>LimitLoadToSessionType</key>
    <string>Aqua</string>
    <key>Nice</key>
    <integer>{nice}</integer>
</dict>
</plist>
"#,
            label = escape(label)?,
            program = escape(utf8(&self.program)?)?,
            stdout = escape(utf8(&self.stdout)?)?,
            stderr = escape(utf8(&self.stderr)?)?,
            nice = self.nice,
        ))
    }
}

/// Finds a program in `PATH`, or else beside the running one. Links are kept, since they often
/// outlive the versions they name.
pub fn find_program(name: &str) -> io::Result<PathBuf> {
    let beside = env::current_exe()?.with_file_name(name);
    env::var_os("PATH")
        .and_then(|path| find_in(&path, name))
        .or_else(|| beside.is_file().then_some(beside))
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, format!("'{name}' is not in $PATH"))
        })
}

fn find_in(path: &std::ffi::OsStr, name: &str) -> Option<PathBuf> {
    let program = env::split_paths(path).map(|dir| dir.join(name)).find(|path| path.is_file())?;
    std::path::absolute(program).ok()
}

fn domain() -> String { format!("gui/{}", unsafe { libc::getuid() }) }

fn utf8(path: &Path) -> io::Result<&str> {
    path.to_str().ok_or_else(|| io::Error::other("the path is not valid UTF-8"))
}

fn write(path: &Path, contents: &str) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, contents)
}

fn launchctl(args: &[&str]) -> io::Result<()> {
    let status = Command::new("/bin/launchctl").args(args).status()?;
    if status.success() {
        return Ok(());
    }
    let command = args.join(" ");
    Err(io::Error::other(format!("launchctl {command} failed ({status})")))
}

/// The contents to write, if the installed definition differs.
fn outdated(path: &Path, contents: &str) -> io::Result<Option<String>> {
    // Nix and Home Manager own these links and their arguments.
    if fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Ok(None);
    }
    match fs::read_to_string(path) {
        Ok(existing) if existing == contents => Ok(None),
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(Some(contents.to_owned())),
    }
}

fn escape(value: &str) -> io::Result<String> {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => escaped += "&amp;",
            '<' => escaped += "&lt;",
            '>' => escaped += "&gt;",
            '"' => escaped += "&quot;",
            '\'' => escaped += "&apos;",
            '\r' => escaped += "&#13;",
            '\0'..='\u{8}' | '\u{B}' | '\u{C}' | '\u{E}'..='\u{1F}' | '\u{FFFE}' | '\u{FFFF}' => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "invalid XML character in a launchd definition",
                ));
            }
            _ => escaped.push(ch),
        }
    }
    Ok(escaped)
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;

    #[test]
    fn an_externally_managed_definition_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (managed, agent) = (dir.path().join("managed"), dir.path().join("agent"));
        assert_eq!(outdated(&agent, "new").unwrap().as_deref(), Some("new"));
        fs::write(&managed, "theirs").unwrap();
        assert_eq!(outdated(&managed, "theirs").unwrap(), None);
        assert_eq!(outdated(&managed, "new").unwrap().as_deref(), Some("new"));
        symlink(&managed, &agent).unwrap();
        assert_eq!(outdated(&agent, "new").unwrap(), None);
    }

    #[test]
    fn programs_are_found_by_their_stable_links() {
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("app");
        fs::write(dir.path().join("app-1.0"), "").unwrap();
        symlink("app-1.0", &link).unwrap();
        assert_eq!(find_in(dir.path().as_os_str(), "app"), Some(link));
        assert_eq!(find_in(dir.path().as_os_str(), "other"), None);
    }

    #[test]
    fn definitions_are_valid_property_lists() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.plist");
        let mut definition = Definition {
            program: "/Applications/A & B.app/a".into(),
            environment: vec![("PATH", "/bin:<x>".into()), ("LOG", "info".into())],
            stdout: "/tmp/out.log".into(),
            stderr: "/tmp/err.log".into(),
            nice: 0,
        };
        fs::write(&path, definition.plist("com.example.app").unwrap()).unwrap();
        let read = |key: &str| {
            let output = Command::new("/usr/bin/plutil")
                .args(["-extract", key, "raw", "-o", "-"])
                .arg(&path)
                .output()
                .unwrap();
            String::from_utf8(output.stdout).unwrap().trim_end().to_owned()
        };
        assert_eq!(read("Label"), "com.example.app");
        assert_eq!(read("ProgramArguments.0"), "/Applications/A & B.app/a");
        assert_eq!(read("EnvironmentVariables.PATH"), "/bin:<x>");
        definition.program = "/bad\0path".into();
        assert!(definition.plist("com.example.app").is_err());
    }
}
