//! Finding the latest release.
use std::process::Command;

use super::Result;

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: String,
    /// Bytes to download, when known.
    pub size: Option<u64>,
}

impl Release {
    /// The latest release of a GitHub `owner/name`, tagged `v1.2.3`. `archive` is the file to
    /// download, with `{version}` in its name.
    ///
    /// GitHub's API answers only 60 requests an hour from one network, so the website is the
    /// fallback.
    pub fn latest(repository: &str, archive: &str) -> Result<Self> {
        Self::from_api(repository, archive).or_else(|_| Self::from_website(repository, archive))
    }

    fn from_api(repository: &str, archive: &str) -> Result<Self> {
        let url = format!("https://api.github.com/repos/{repository}/releases/latest");
        let response = curl(&["--header", "Accept: application/vnd.github+json", &url])?;
        Self::parse(&response, archive).ok_or_else(|| "GitHub sent an unexpected answer.".into())
    }

    fn parse(response: &str, archive: &str) -> Option<Self> {
        let release: serde_json::Value = serde_json::from_str(response).ok()?;
        let version = release["tag_name"].as_str()?.trim_start_matches('v').to_owned();
        let archive = archive.replace("{version}", &version);
        let mut assets = release["assets"].as_array()?.iter();
        let size = assets.find(|asset| asset["name"] == *archive);
        Some(Self {
            version,
            size: size.and_then(|asset| asset["size"].as_u64()),
        })
    }

    /// The website redirects to the latest release's page.
    fn from_website(repository: &str, archive: &str) -> Result<Self> {
        let releases = format!("https://github.com/{repository}/releases");
        let head = |write_out: &str, url: &str| {
            curl(&["--head", "--output", "/dev/null", "--write-out", write_out, url])
        };
        let page = head("%{redirect_url}", &format!("{releases}/latest"))?;
        let (_, tag) = page.rsplit_once("/tag/").ok_or("There are no releases yet.")?;
        let version = tag.trim_start_matches('v').to_owned();
        let archive = archive.replace("{version}", &version);
        // This redirects to the file itself, whose headers are the last ones.
        let url = format!("{releases}/download/{tag}/{archive}");
        let size = curl(&[
            "--head",
            "--location",
            "--output",
            "/dev/null",
            "--write-out",
            "%header{content-length}",
            &url,
        ]);
        Ok(Self {
            version,
            size: size.ok().and_then(|size| size.parse().ok()),
        })
    }

    pub fn is_newer_than(&self, version: &str) -> bool {
        let parts = |version: &str| {
            version
                .split(['.', '-', '+'])
                .map(|part| part.parse::<u64>().unwrap_or_default())
                .collect::<Vec<_>>()
        };
        parts(&self.version) > parts(version)
    }
}

fn curl(args: &[&str]) -> Result<String> {
    let output = Command::new("/usr/bin/curl")
        .args(["--fail", "--silent", "--show-error", "--max-time", "10"])
        .args(args)
        .output()
        .map_err(|error| format!("Couldn’t run curl: {error}"))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned());
    }
    tracing::warn!(stderr = %String::from_utf8_lossy(&output.stderr), "GitHub request failed");
    // Curl exits with 22 when the server answers with an error.
    Err(match output.status.code() {
        Some(22) => "GitHub isn’t responding as expected. Try again later.",
        _ => "Check your internet connection and try again.",
    }
    .into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(version: &str) -> Release { Release { version: version.into(), size: None } }

    #[test]
    fn versions_compare_numerically() {
        assert!(release("0.10.0").is_newer_than("0.9.5"));
        assert!(release("1.0").is_newer_than("0.9.5"));
        assert!(!release("0.9.5").is_newer_than("0.9.5"));
        assert!(!release("0.9.4").is_newer_than("0.9.5"));
    }

    #[test]
    fn the_api_names_the_version_and_the_archive_size() {
        let response = r#"{"tag_name": "v1.2.3", "assets": [
            {"name": "app-cli-1.2.3.tar.gz", "size": 1},
            {"name": "app-1.2.3.tar.gz", "size": 200}
        ]}"#;
        let release = Release::parse(response, "app-{version}.tar.gz").unwrap();
        assert_eq!((release.version.as_str(), release.size), ("1.2.3", Some(200)));
        assert_eq!(Release::parse(response, "other").unwrap().size, None);
        assert_eq!(Release::parse(r#"{"message": "rate limited"}"#, "app"), None);
    }
}
