//! Semantic Versioning (SemVer 2.0.0) comparison, channel filtering and Android versionCode rules.

use semver::Version;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Release distribution channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Channel {
    #[default]
    Stable,
    Beta,
    Test,
}

impl Channel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
            Self::Test => "test",
        }
    }

    pub fn display_pt_br(self) -> &'static str {
        match self {
            Self::Stable => "Estável",
            Self::Beta => "Beta",
            Self::Test => "Teste isolado",
        }
    }

    pub fn parse_str(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "stable" => Some(Self::Stable),
            "beta" => Some(Self::Beta),
            "test" => Some(Self::Test),
            _ => None,
        }
    }
}

impl fmt::Display for Channel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Parses a version string accepting an optional leading `v` or `V` (e.g. `v1.2.0` -> `1.2.0`).
pub fn parse_semver(raw: &str) -> Result<Version, String> {
    let trimmed = raw.trim();
    let normalized = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    Version::parse(normalized).map_err(|err| format!("Versão SemVer inválida '{raw}': {err}"))
}

/// Returns `true` when `candidate` is strictly newer than `current` under SemVer 2.0.0.
pub fn is_newer(candidate: &Version, current: &Version) -> bool {
    candidate > current
}

/// Returns `true` when `candidate` is strictly older than `current` (a downgrade).
pub fn is_downgrade(candidate: &Version, current: &Version) -> bool {
    candidate < current
}

/// Returns `true` when a release version is eligible for the selected channel.
///
/// The `Stable` channel strictly excludes pre-releases (`-alpha`, `-beta`, `-rc`, etc.).
pub fn allowed_in_channel(version: &Version, channel: Channel) -> bool {
    match channel {
        Channel::Stable => version.pre.is_empty(),
        Channel::Beta | Channel::Test => true,
    }
}

/// Monotonically increasing, collision-free Android `versionCode` formula:
///
/// `major * 1_000_000 + minor * 1_000 + patch`
///
/// Guarantees:
/// - `v1.0.0` (legacy `10000`) < `v1.1.0` (legacy `10100`) < `v1.1.0+` (`1_001_000+`).
/// - Collision-free for `major <= 2000`, `minor < 1000`, `patch < 1000` (well below `i32::MAX`).
pub fn android_version_code(version: &Version) -> Result<u32, String> {
    if version.major > 2000 || version.minor >= 1000 || version.patch >= 1000 {
        return Err(format!(
            "Versão {version} excede os limites seguros do versionCode Android (major<=2000, minor<1000, patch<1000)."
        ));
    }
    let code = version.major * 1_000_000 + version.minor * 1_000 + version.patch;
    u32::try_from(code).map_err(|_| format!("Overflow ao calcular versionCode para {version}."))
}

/// Formats an ISO-8601 / RFC-3339 timestamp prefix (`YYYY-MM-DD...`) as `DD/MM/YYYY`.
pub fn format_date_br(rfc3339: &str) -> String {
    let s = rfc3339.trim();
    if s.len() >= 10
        && s.as_bytes()[4] == b'-'
        && s.as_bytes()[7] == b'-'
        && s[0..4].bytes().all(|b| b.is_ascii_digit())
        && s[5..7].bytes().all(|b| b.is_ascii_digit())
        && s[8..10].bytes().all(|b| b.is_ascii_digit())
    {
        format!("{}/{}/{}", &s[8..10], &s[5..7], &s[0..4])
    } else {
        String::new()
    }
}
