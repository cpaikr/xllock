//! Where `xllock upgrade` finds published releases, the version they name,
//! and bounded downloads of their assets.
//!
//! Releases are read through GitHub's latest-release asset links on
//! `github.com`, not the REST API, so the unauthenticated API rate limit does
//! not apply. GitHub's "latest" release is the newest stable one: drafts and
//! pre-releases are never latest.

use std::fmt;
use std::io::Read as _;
use std::time::Duration;

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The release target this build is, if any. The release asset contract
/// names it in the archive (`xllock-<version>-win32-x64.tar.gz`).
pub const TARGET: Option<&str> = if cfg!(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")) {
    Some("win32-x64")
} else {
    None
};

/// The repository that owns releases, as installation receipts name it.
pub const REPOSITORY: &str = "cpaikr/xllock";
const RELEASE_ORIGIN: &str = "https://github.com";
const RELEASE_PATH: &str = "/cpaikr/xllock/releases";
pub const RELEASE_PAGE_PREFIX: &str = "https://github.com/cpaikr/xllock/releases/tag/";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Test hooks. They exist only in debug builds, which `cargo test` runs;
/// a release build has neither the code nor the names, and `publish.ps1`
/// refuses an executable that contains them.
#[cfg(debug_assertions)]
pub mod fixture {
    /// An origin such as `http://127.0.0.1:1234` serving release paths in
    /// place of `https://github.com`.
    pub const RELEASE_ORIGIN: &str = "XLLOCK_FIXTURE_RELEASE_ORIGIN";
    /// The version the running executable claims, so a test build can play
    /// an older installation.
    pub const RUNNING_VERSION: &str = "XLLOCK_FIXTURE_RUNNING_VERSION";
}

/// A plain `MAJOR.MINOR.PATCH` release version. Pre-release and build
/// identities are unrepresentable: they are not stable releases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
}

impl Version {
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split('.');
        let mut component = || {
            parts
                .next()
                .filter(|part| {
                    !part.is_empty()
                        && part.bytes().all(|byte| byte.is_ascii_digit())
                        && (part.len() == 1 || !part.starts_with('0'))
                })
                .and_then(|part| part.parse().ok())
        };
        let version = Self { major: component()?, minor: component()?, patch: component()? };
        parts.next().is_none().then_some(version)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

impl serde::Serialize for Version {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

/// Where releases are downloaded from.
pub struct Origin {
    base: String,
    /// A test origin: plain HTTP is allowed and no proxy is used.
    fixture: bool,
}

impl Origin {
    pub fn from_environment() -> Self {
        #[cfg(debug_assertions)]
        if let Ok(origin) = std::env::var(fixture::RELEASE_ORIGIN) {
            return Self { base: origin.trim_end_matches('/').to_owned(), fixture: true };
        }
        Self { base: RELEASE_ORIGIN.to_owned(), fixture: false }
    }

    pub fn latest_manifest_url(&self) -> String {
        format!("{}{RELEASE_PATH}/latest/download/release-manifest.json", self.base)
    }

    pub fn asset_url(&self, tag: &str, name: &str) -> String {
        format!("{}{RELEASE_PATH}/download/{tag}/{name}", self.base)
    }

    pub fn client(&self) -> Result<reqwest::blocking::Client, String> {
        let mut builder = reqwest::blocking::Client::builder()
            .user_agent(concat!("xllock/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(CONNECT_TIMEOUT)
            // Redirects lead from github.com to the release asset host; none
            // may leave TLS. Only a test origin is plain HTTP.
            .https_only(!self.fixture);
        if self.fixture {
            builder = builder.no_proxy();
        }
        builder.build().map_err(|e| format!("could not start the HTTP client: {}", chain(&e)))
    }
}

/// Why a release resource could not be fetched; each variant carries the
/// message for the person.
#[derive(Debug)]
pub enum FetchError {
    /// The origin could not be reached or did not answer usably; a retry
    /// may succeed.
    Unavailable(String),
    /// The response exceeds its size bound, so the release itself is wrong.
    TooLarge(String),
}

/// GETs a release resource of at most `limit` bytes; `None` when the origin
/// answers 404, which GitHub does for an asset no release provides.
pub fn fetch(
    client: &reqwest::blocking::Client,
    url: &str,
    limit: usize,
    label: &str,
    timeout: Duration,
) -> Result<Option<Vec<u8>>, FetchError> {
    let too_large = || FetchError::TooLarge(format!("the {label} exceeds {limit} bytes"));
    let response = client.get(url).timeout(timeout).send().map_err(|e| {
        FetchError::Unavailable(if e.is_timeout() {
            format!("the {label} download exceeded {} seconds", timeout.as_secs())
        } else {
            format!("the {label} request failed: {}", chain(&e))
        })
    })?;
    let status = response.status();
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !status.is_success() {
        return Err(FetchError::Unavailable(format!("the {label} request returned HTTP {}", status.as_u16())));
    }
    if response.content_length().is_some_and(|length| usize::try_from(length).map_or(true, |length| length > limit)) {
        return Err(too_large());
    }
    let mut body = Vec::new();
    response
        .take(limit as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|e| FetchError::Unavailable(format!("the {label} download was interrupted: {e}")))?;
    if body.len() > limit {
        return Err(too_large());
    }
    Ok(Some(body))
}

/// An error and its sources on one line: reqwest's own message rarely says
/// what failed (TLS, proxy, name resolution).
fn chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::Version;

    #[test]
    fn versions_order_numerically_and_reject_non_release_identities() {
        let parse = |text| Version::parse(text).unwrap();
        assert!(parse("0.10.0") > parse("0.9.9"));
        assert!(parse("1.0.0") > parse("0.99.99"));
        assert_eq!(parse("0.1.0").to_string(), "0.1.0");
        for invalid in ["", "1.2", "1.2.3.4", "01.2.3", "1.2.3-rc.1", "1.2.3+build", "v1.2.3", "1..3"] {
            assert_eq!(Version::parse(invalid), None, "{invalid}");
        }
    }
}
