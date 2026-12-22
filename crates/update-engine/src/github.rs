//! GitHub Releases API client and isolated manifest-feed client.
//!
//! Features:
//! - No embedded private tokens.
//! - HTTPS-only + strict host allowlist on every request and every redirect hop.
//! - Conditional requests (`If-None-Match` / `ETag`) with local cache support.
//! - Rate-limit detection (`X-RateLimit-Remaining`, `Retry-After`, HTTP 403/429).
//! - Explicit filtering of drafts and prereleases on the stable channel.
//! - Retrieval and cryptographic verification of `updates.json` + `updates.json.sig` + `SHA256SUMS.txt`.

use crate::manifest::{
    CHECKSUMS_FILENAME, MANIFEST_FILENAME, MANIFEST_SIGNATURE_FILENAME, ManifestSignature,
    UpdateManifest, parse_sha256sums,
};
use crate::platform::EnvironmentInfo;
use crate::security::{
    AuthenticityPolicy, IntegrityStatus, SignatureStatus, UrlPolicy, is_valid_sha256_hex,
    validate_download_url, verify_manifest_signature,
};
use crate::selector::{
    ReleaseAssetInfo, SelectedArtifact, select_from_github_assets, select_from_manifest,
};
use crate::state::{AvailableUpdate, UpdateError};
use crate::version::{
    Channel, allowed_in_channel, format_date_br, is_downgrade, is_newer, parse_semver,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::Read;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const DEFAULT_GITHUB_API_LATEST_URL: &str =
    "https://api.github.com/repos/enthonyaraujo/controlab/releases/latest";
pub const DEFAULT_REPOSITORY_URL: &str = "https://github.com/enthonyaraujo/controlab";
pub const USER_AGENT: &str = concat!("ControLAB/", env!("CARGO_PKG_VERSION"));
const MAX_REDIRECTS: usize = 5;
const MAX_METADATA_BYTES: u64 = 4 * 1024 * 1024;

/// Cached check state persisted between runs to enable conditional `ETag` requests.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateCheckCache {
    pub etag: Option<String>,
    pub checked_at_unix: u64,
    pub last_result: Option<CachedReleaseCheck>,
}

impl UpdateCheckCache {
    // A 304 has no body. After a restart the preferences only contain metadata,
    // so fetch the complete release and verify it again before reusing an ETag.
    fn conditional_etag(&self) -> Option<&str> {
        self.last_result.as_ref()?;
        self.etag.as_deref()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CachedReleaseCheck {
    UpToDate,
    Available(Box<AvailableUpdate>),
}

/// Configuration for release discovery and verification.
#[derive(Debug, Clone)]
pub struct CheckConfig {
    pub current_version: String,
    pub channel: Channel,
    pub environment: EnvironmentInfo,
    /// Endpoint for either GitHub Releases API (`.../releases/latest`) or a direct `updates.json` feed.
    pub endpoint_url: String,
    /// When `true`, `endpoint_url` points directly to a `updates.json` manifest (used by isolated test channels).
    pub direct_manifest_feed: bool,
    pub url_policy: UrlPolicy,
    pub authenticity: AuthenticityPolicy,
    pub timeout: Duration,
    pub repository_url: String,
}

impl CheckConfig {
    pub fn production(current_version: impl Into<String>, environment: EnvironmentInfo) -> Self {
        // Optional compile-time override strictly for isolated E2E test builds (never set in production).
        if let Some(feed) = option_env!("CONTROLAB_UPDATE_TEST_FEED_URL") {
            let mut trusted = AuthenticityPolicy::production().trusted_keys;
            if let Some(pubkey_spec) = option_env!("CONTROLAB_UPDATE_TEST_PUBKEY") {
                trusted.extend(crate::security::parse_public_keys_spec(pubkey_spec));
            }
            let channel = option_env!("CONTROLAB_UPDATE_TEST_CHANNEL")
                .and_then(Channel::parse_str)
                .unwrap_or(Channel::Test);
            return Self {
                current_version: current_version.into(),
                channel,
                environment,
                endpoint_url: feed.to_owned(),
                direct_manifest_feed: feed.ends_with(".json"),
                url_policy: UrlPolicy::isolated_test(&[]),
                authenticity: AuthenticityPolicy::with_trusted_keys(trusted),
                timeout: Duration::from_secs(15),
                repository_url: DEFAULT_REPOSITORY_URL.to_owned(),
            };
        }

        Self {
            current_version: current_version.into(),
            channel: Channel::Stable,
            environment,
            endpoint_url: DEFAULT_GITHUB_API_LATEST_URL.to_owned(),
            direct_manifest_feed: false,
            url_policy: UrlPolicy::production(),
            authenticity: AuthenticityPolicy::production(),
            timeout: Duration::from_secs(15),
            repository_url: DEFAULT_REPOSITORY_URL.to_owned(),
        }
    }
}

/// Outcome of an update check, together with refreshed cache metadata.
#[derive(Debug, Clone)]
pub struct CheckOutcome {
    pub result: CheckResult,
    pub cache: UpdateCheckCache,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckResult {
    UpToDate {
        current_version: String,
        checked_at_unix: u64,
    },
    Available(Box<AvailableUpdate>),
}

/// Raw HTTP response returned by `http_get_checked`.
pub(crate) struct HttpBytes {
    pub status: u16,
    pub body: Vec<u8>,
    pub etag: Option<String>,
    pub retry_after_secs: Option<u64>,
    pub rate_limit_remaining: Option<u64>,
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Builds a `ureq::Agent` configured with rustls, timeout, HTTPS enforcement and manual redirects.
pub(crate) fn build_agent(timeout: Duration, require_https: bool) -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .https_only(require_https)
        .http_status_as_error(false)
        .max_redirects(0)
        .build();
    ureq::Agent::new_with_config(config)
}

/// Maps `ureq::Error` into our categorized `UpdateError`.
pub(crate) fn classify_ureq_error(err: ureq::Error) -> UpdateError {
    let msg = err.to_string();
    let lower = msg.to_ascii_lowercase();
    match err {
        ureq::Error::Timeout(_) => UpdateError::Timeout(msg),
        ureq::Error::HostNotFound => UpdateError::DnsError(msg),
        ureq::Error::Tls(_) => UpdateError::TlsError(msg),
        ureq::Error::StatusCode(403) => UpdateError::HttpForbidden(msg),
        ureq::Error::StatusCode(404) => UpdateError::HttpNotFound(msg),
        ureq::Error::StatusCode(429) => UpdateError::RateLimited {
            retry_after_secs: None,
        },
        ureq::Error::StatusCode(status) => UpdateError::HttpStatus {
            status,
            detail: msg,
        },
        ureq::Error::Io(io_err) => {
            if lower.contains("dns")
                || lower.contains("name or service")
                || lower.contains("lookup")
            {
                UpdateError::DnsError(io_err.to_string())
            } else if lower.contains("timed out") || lower.contains("timeout") {
                UpdateError::Timeout(io_err.to_string())
            } else {
                UpdateError::Offline(io_err.to_string())
            }
        }
        _ => {
            if lower.contains("tls") || lower.contains("certificate") || lower.contains("ssl") {
                UpdateError::TlsError(msg)
            } else if lower.contains("dns") {
                UpdateError::DnsError(msg)
            } else if lower.contains("timeout") {
                UpdateError::Timeout(msg)
            } else {
                UpdateError::Offline(msg)
            }
        }
    }
}

/// Performs an HTTP GET following up to `MAX_REDIRECTS` redirects, validating EVERY hop URL.
pub(crate) fn http_get_checked(
    url: &str,
    accept: &str,
    if_none_match: Option<&str>,
    url_policy: &UrlPolicy,
    timeout: Duration,
    max_bytes: u64,
) -> Result<HttpBytes, UpdateError> {
    let agent = build_agent(timeout, url_policy.require_https);
    let mut current_url = url.to_owned();
    for hop in 0..=MAX_REDIRECTS {
        validate_download_url(&current_url, url_policy).map_err(UpdateError::UnauthorizedUrl)?;
        let mut req = agent
            .get(&current_url)
            .header("Accept", accept)
            .header("User-Agent", USER_AGENT);
        if hop == 0
            && let Some(etag) = if_none_match
            && !etag.trim().is_empty()
        {
            req = req.header("If-None-Match", etag);
        }
        let mut response = req.call().map_err(classify_ureq_error)?;
        let status = response.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let Some(loc) = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
            else {
                return Err(UpdateError::InvalidMetadata(
                    "Redirecionamento HTTP sem cabeçalho Location.".into(),
                ));
            };
            let next_url = resolve_redirect(&current_url, &loc)?;
            validate_download_url(&next_url, url_policy).map_err(UpdateError::UnauthorizedUrl)?;
            current_url = next_url;
            continue;
        }
        let etag = response
            .headers()
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let retry_after_secs = response
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
            .or_else(|| {
                let reset = response
                    .headers()
                    .get("x-ratelimit-reset")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.trim().parse::<u64>().ok())?;
                let now = now_unix_secs();
                Some(reset.saturating_sub(now))
            });
        let rate_limit_remaining = response
            .headers()
            .get("x-ratelimit-remaining")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok());

        if status == 304 {
            return Ok(HttpBytes {
                status,
                body: Vec::new(),
                etag,
                retry_after_secs,
                rate_limit_remaining,
            });
        }

        let mut reader = response.body_mut().as_reader().take(max_bytes + 1);
        let mut body = Vec::new();
        reader
            .read_to_end(&mut body)
            .map_err(|err| UpdateError::Io(format!("Falha ao ler resposta HTTP: {err}")))?;
        if body.len() as u64 > max_bytes {
            return Err(UpdateError::InvalidMetadata(format!(
                "Resposta de metadados excede o limite de {max_bytes} bytes."
            )));
        }
        return Ok(HttpBytes {
            status,
            body,
            etag,
            retry_after_secs,
            rate_limit_remaining,
        });
    }
    Err(UpdateError::InvalidMetadata(
        "Número máximo de redirecionamentos HTTP excedido.".into(),
    ))
}

pub(crate) fn resolve_redirect(base_url: &str, location: &str) -> Result<String, UpdateError> {
    let loc = location.trim();
    if loc.contains("://") {
        return Ok(loc.to_owned());
    }
    let (scheme, rest) = base_url
        .split_once("://")
        .ok_or_else(|| UpdateError::UnauthorizedUrl(base_url.to_owned()))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if loc.starts_with('/') {
        Ok(format!("{scheme}://{authority}{loc}"))
    } else {
        let base_dir = base_url.rsplit_once('/').map_or(base_url, |(dir, _)| dir);
        Ok(format!("{base_dir}/{loc}"))
    }
}

/// Checks for updates using GitHub Releases API or a direct `updates.json` feed.
pub fn check_for_updates(
    config: &CheckConfig,
    cache: Option<&UpdateCheckCache>,
) -> Result<CheckOutcome, UpdateError> {
    let current_ver =
        parse_semver(&config.current_version).map_err(UpdateError::InvalidMetadata)?;
    let now = now_unix_secs();

    if config.direct_manifest_feed {
        return check_direct_manifest_feed(config, &current_ver, cache, now);
    }

    let prev_etag = cache.and_then(UpdateCheckCache::conditional_etag);
    let resp = http_get_checked(
        &config.endpoint_url,
        "application/vnd.github+json",
        prev_etag,
        &config.url_policy,
        config.timeout,
        MAX_METADATA_BYTES,
    )?;

    if resp.status == 304
        && let Some(prev) = cache
        && let Some(cached_result) = &prev.last_result
    {
        let refreshed_cache = UpdateCheckCache {
            etag: resp.etag.or_else(|| prev.etag.clone()),
            checked_at_unix: now,
            last_result: Some(cached_result.clone()),
        };
        let result = match cached_result {
            CachedReleaseCheck::UpToDate => CheckResult::UpToDate {
                current_version: current_ver.to_string(),
                checked_at_unix: now,
            },
            CachedReleaseCheck::Available(upd) => CheckResult::Available(upd.clone()),
        };
        return Ok(CheckOutcome {
            result,
            cache: refreshed_cache,
        });
    }

    check_http_status(&resp)?;

    let release: Value = serde_json::from_slice(&resp.body).map_err(|err| {
        UpdateError::InvalidMetadata(format!("JSON da API do GitHub inválido: {err}"))
    })?;
    if !release.is_object() {
        return Err(UpdateError::InvalidMetadata(
            "A resposta da API do GitHub não é um objeto JSON.".into(),
        ));
    }

    let draft = release["draft"].as_bool().unwrap_or(false);
    let prerelease = release["prerelease"].as_bool().unwrap_or(false);
    if draft {
        return Ok(up_to_date_outcome(&current_ver, now, resp.etag));
    }
    if prerelease && config.channel == Channel::Stable {
        return Ok(up_to_date_outcome(&current_ver, now, resp.etag));
    }

    let tag_name = release["tag_name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            UpdateError::InvalidMetadata("Campo 'tag_name' ausente na release.".into())
        })?;
    let candidate_ver = parse_semver(tag_name).map_err(UpdateError::InvalidMetadata)?;
    if !allowed_in_channel(&candidate_ver, config.channel) {
        return Ok(up_to_date_outcome(&current_ver, now, resp.etag));
    }
    if !is_newer(&candidate_ver, &current_ver) {
        return Ok(up_to_date_outcome(&current_ver, now, resp.etag));
    }

    let html_url = release["html_url"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .unwrap_or_else(|| format!("{}/releases/tag/{tag_name}", config.repository_url));
    let published_at = release["published_at"].as_str().unwrap_or("").to_owned();
    let release_notes = release["body"].as_str().unwrap_or("").trim().to_owned();

    let assets = parse_github_assets(&release["assets"])?;
    let manifest_asset = assets.iter().find(|a| a.name == MANIFEST_FILENAME);
    let sig_asset = assets
        .iter()
        .find(|a| a.name == MANIFEST_SIGNATURE_FILENAME);
    let sums_asset = assets.iter().find(|a| a.name == CHECKSUMS_FILENAME);

    let checksums = if let Some(sums) = sums_asset {
        fetch_checksums(&sums.download_url, &config.url_policy, config.timeout)?
    } else {
        BTreeMap::new()
    };

    let (selected, signature, final_notes, final_published) = if let Some(m_asset) = manifest_asset
    {
        let m_bytes = fetch_asset_bytes(&m_asset.download_url, &config.url_policy, config.timeout)?;
        let manifest: UpdateManifest = serde_json::from_slice(&m_bytes).map_err(|err| {
            UpdateError::InvalidMetadata(format!("updates.json malformado: {err}"))
        })?;
        let manifest_ver = manifest
            .validate(&config.url_policy)
            .map_err(UpdateError::InvalidMetadata)?;
        if is_downgrade(&manifest_ver, &current_ver) {
            return Err(UpdateError::DowngradeBlocked {
                current: current_ver.to_string(),
                candidate: manifest_ver.to_string(),
            });
        }
        if manifest_ver != candidate_ver {
            return Err(UpdateError::InvalidMetadata(format!(
                "Versão em updates.json ({manifest_ver}) diverge da tag do GitHub ({candidate_ver})."
            )));
        }

        let signature = if let Some(s_asset) = sig_asset {
            let s_bytes =
                fetch_asset_bytes(&s_asset.download_url, &config.url_policy, config.timeout)?;
            let sig: ManifestSignature = serde_json::from_slice(&s_bytes).map_err(|err| {
                UpdateError::SignatureInvalid(format!("updates.json.sig malformado: {err}"))
            })?;
            verify_manifest_signature(&m_bytes, &sig, &config.authenticity.trusted_keys)
        } else {
            SignatureStatus::UnsignedLegacy
        };

        // Cross-check manifest artifact hashes against SHA256SUMS.txt if present.
        let mut selected = select_from_manifest(&config.environment, &manifest.artifacts);
        if let Some(ref sel) = selected
            && let (Some(m_hash), Some(s_hash)) =
                (sel.sha256.as_deref(), checksums.get(&sel.filename))
            && !m_hash.eq_ignore_ascii_case(s_hash)
        {
            return Err(UpdateError::IntegrityMismatch(format!(
                "SHA-256 de '{}' diverge entre updates.json e SHA256SUMS.txt.",
                sel.filename
            )));
        }
        if let Some(ref mut sel) = selected {
            validate_download_url(&sel.url, &config.url_policy)
                .map_err(UpdateError::UnauthorizedUrl)?;
        }
        let notes = if manifest.release_notes.trim().is_empty() {
            release_notes
        } else {
            manifest.release_notes
        };
        let pub_at = if manifest.published_at.trim().is_empty() {
            published_at
        } else {
            manifest.published_at
        };
        (selected, signature, notes, pub_at)
    } else {
        // Legacy GitHub release without updates.json (e.g. v1.0.0 / v1.1.0).
        let selected = select_from_github_assets(&config.environment, &assets, &checksums);
        if let Some(ref sel) = selected {
            validate_download_url(&sel.url, &config.url_policy)
                .map_err(UpdateError::UnauthorizedUrl)?;
        }
        (
            selected,
            SignatureStatus::UnsignedLegacy,
            release_notes,
            published_at,
        )
    };

    if let SignatureStatus::Invalid { reason } = &signature {
        return Err(UpdateError::SignatureInvalid(reason.clone()));
    }

    let compatibility_warning = build_compatibility_warning(&config.environment, selected.as_ref());
    let integrity = match selected.as_ref().and_then(|a| a.sha256.as_ref()) {
        Some(_) => IntegrityStatus::Pending,
        None => IntegrityStatus::Unavailable,
    };

    let available = AvailableUpdate {
        version: candidate_ver.to_string(),
        tag: tag_name.to_owned(),
        published_date_br: format_date_br(&final_published),
        published_at: final_published,
        release_url: html_url,
        release_notes: final_notes,
        channel: config.channel,
        artifact: selected,
        signature,
        integrity,
        compatibility_warning,
    };

    Ok(CheckOutcome {
        result: CheckResult::Available(Box::new(available.clone())),
        cache: UpdateCheckCache {
            etag: resp.etag,
            checked_at_unix: now,
            last_result: Some(CachedReleaseCheck::Available(Box::new(available))),
        },
    })
}

fn check_direct_manifest_feed(
    config: &CheckConfig,
    current_ver: &semver::Version,
    cache: Option<&UpdateCheckCache>,
    now: u64,
) -> Result<CheckOutcome, UpdateError> {
    let prev_etag = cache.and_then(UpdateCheckCache::conditional_etag);
    let resp = http_get_checked(
        &config.endpoint_url,
        "application/json",
        prev_etag,
        &config.url_policy,
        config.timeout,
        MAX_METADATA_BYTES,
    )?;

    if resp.status == 304
        && let Some(prev) = cache
        && let Some(cached_result) = &prev.last_result
    {
        let refreshed_cache = UpdateCheckCache {
            etag: resp.etag.or_else(|| prev.etag.clone()),
            checked_at_unix: now,
            last_result: Some(cached_result.clone()),
        };
        let result = match cached_result {
            CachedReleaseCheck::UpToDate => CheckResult::UpToDate {
                current_version: current_ver.to_string(),
                checked_at_unix: now,
            },
            CachedReleaseCheck::Available(upd) => CheckResult::Available(upd.clone()),
        };
        return Ok(CheckOutcome {
            result,
            cache: refreshed_cache,
        });
    }

    check_http_status(&resp)?;
    let manifest: UpdateManifest = serde_json::from_slice(&resp.body)
        .map_err(|err| UpdateError::InvalidMetadata(format!("updates.json inválido: {err}")))?;
    let candidate_ver = manifest
        .validate(&config.url_policy)
        .map_err(UpdateError::InvalidMetadata)?;

    if !allowed_in_channel(&candidate_ver, config.channel) {
        return Ok(up_to_date_outcome(current_ver, now, resp.etag));
    }
    if is_downgrade(&candidate_ver, current_ver) {
        return Err(UpdateError::DowngradeBlocked {
            current: current_ver.to_string(),
            candidate: candidate_ver.to_string(),
        });
    }
    if !is_newer(&candidate_ver, current_ver) {
        return Ok(up_to_date_outcome(current_ver, now, resp.etag));
    }

    // Fetch detached signature at `<endpoint_url>.sig`
    let sig_url = format!("{}.sig", config.endpoint_url);
    let sig_resp = http_get_checked(
        &sig_url,
        "application/json",
        None,
        &config.url_policy,
        config.timeout,
        MAX_METADATA_BYTES,
    )?;
    let signature = if sig_resp.status == 404 {
        SignatureStatus::UnsignedLegacy
    } else {
        check_http_status(&sig_resp)?;
        let sig: ManifestSignature = serde_json::from_slice(&sig_resp.body).map_err(|err| {
            UpdateError::SignatureInvalid(format!("updates.json.sig inválido: {err}"))
        })?;
        verify_manifest_signature(&resp.body, &sig, &config.authenticity.trusted_keys)
    };

    if let SignatureStatus::Invalid { reason } = &signature {
        return Err(UpdateError::SignatureInvalid(reason.clone()));
    }

    let selected = select_from_manifest(&config.environment, &manifest.artifacts);
    let compatibility_warning = build_compatibility_warning(&config.environment, selected.as_ref());
    let integrity = match selected.as_ref().and_then(|a| a.sha256.as_ref()) {
        Some(_) => IntegrityStatus::Pending,
        None => IntegrityStatus::Unavailable,
    };

    let available = AvailableUpdate {
        version: candidate_ver.to_string(),
        tag: manifest.tag.clone(),
        published_date_br: format_date_br(&manifest.published_at),
        published_at: manifest.published_at,
        release_url: format!("{}/releases/tag/{}", config.repository_url, manifest.tag),
        release_notes: manifest.release_notes,
        channel: manifest.channel,
        artifact: selected,
        signature,
        integrity,
        compatibility_warning,
    };

    Ok(CheckOutcome {
        result: CheckResult::Available(Box::new(available.clone())),
        cache: UpdateCheckCache {
            etag: resp.etag,
            checked_at_unix: now,
            last_result: Some(CachedReleaseCheck::Available(Box::new(available))),
        },
    })
}

fn up_to_date_outcome(
    current_ver: &semver::Version,
    now: u64,
    etag: Option<String>,
) -> CheckOutcome {
    CheckOutcome {
        result: CheckResult::UpToDate {
            current_version: current_ver.to_string(),
            checked_at_unix: now,
        },
        cache: UpdateCheckCache {
            etag,
            checked_at_unix: now,
            last_result: Some(CachedReleaseCheck::UpToDate),
        },
    }
}

fn check_http_status(resp: &HttpBytes) -> Result<(), UpdateError> {
    if (200..300).contains(&resp.status) {
        return Ok(());
    }
    let body_hint = String::from_utf8_lossy(&resp.body);
    let api_message = serde_json::from_str::<Value>(&body_hint)
        .ok()
        .and_then(|v| v["message"].as_str().map(str::to_owned))
        .unwrap_or_default();

    match resp.status {
        429 => Err(UpdateError::RateLimited {
            retry_after_secs: resp.retry_after_secs,
        }),
        403 => {
            let lower = api_message.to_ascii_lowercase();
            if resp.rate_limit_remaining == Some(0) || lower.contains("rate limit") {
                Err(UpdateError::RateLimited {
                    retry_after_secs: resp.retry_after_secs,
                })
            } else {
                Err(UpdateError::HttpForbidden(if api_message.is_empty() {
                    "HTTP 403".into()
                } else {
                    api_message
                }))
            }
        }
        404 => Err(UpdateError::HttpNotFound(if api_message.is_empty() {
            "Release não encontrada".into()
        } else {
            api_message
        })),
        status => Err(UpdateError::HttpStatus {
            status,
            detail: api_message,
        }),
    }
}

fn parse_github_assets(value: &Value) -> Result<Vec<ReleaseAssetInfo>, UpdateError> {
    let Some(arr) = value.as_array() else {
        return Ok(Vec::new());
    };
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(name) = item["name"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let Some(url) = item["browser_download_url"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let size = item["size"].as_u64().unwrap_or(0);
        let sha256 = item["digest"]
            .as_str()
            .and_then(|d| d.strip_prefix("sha256:"))
            .map(|h| h.trim().to_ascii_lowercase())
            .filter(|h| is_valid_sha256_hex(h));
        out.push(ReleaseAssetInfo {
            name: name.to_owned(),
            download_url: url.to_owned(),
            size,
            sha256,
        });
    }
    Ok(out)
}

fn fetch_asset_bytes(
    url: &str,
    url_policy: &UrlPolicy,
    timeout: Duration,
) -> Result<Vec<u8>, UpdateError> {
    let resp = http_get_checked(
        url,
        "application/octet-stream",
        None,
        url_policy,
        timeout,
        MAX_METADATA_BYTES,
    )?;
    check_http_status(&resp)?;
    Ok(resp.body)
}

fn fetch_checksums(
    url: &str,
    url_policy: &UrlPolicy,
    timeout: Duration,
) -> Result<BTreeMap<String, String>, UpdateError> {
    let bytes = fetch_asset_bytes(url, url_policy, timeout)?;
    let text = String::from_utf8(bytes).map_err(|err| {
        UpdateError::InvalidMetadata(format!("SHA256SUMS.txt não é UTF-8: {err}"))
    })?;
    parse_sha256sums(&text).map_err(UpdateError::InvalidMetadata)
}

fn build_compatibility_warning(
    env: &EnvironmentInfo,
    selected: Option<&SelectedArtifact>,
) -> Option<String> {
    let artifact = selected?;
    if env.platform == crate::platform::Platform::Android {
        if let (Some(installed_cert), Some(target_cert)) = (
            env.android_signing_cert_sha256.as_deref(),
            artifact.android_cert_sha256.as_deref(),
        ) && !installed_cert.eq_ignore_ascii_case(target_cert)
        {
            return Some(
                "Atenção: o APK instalado usa uma assinatura diferente da nova release (por exemplo, chave debug de uma versão anterior). O Android não permite atualizar diretamente entre certificados diferentes. Exporte seus scripts/preferências antes de desinstalar a versão antiga e instalar a nova."
                    .into(),
            );
        }
        if let (Some(installed_code), Some(target_code)) = (
            env.android_version_code,
            artifact.android_version_code.map(u64::from),
        ) && target_code <= installed_code
        {
            return Some(format!(
                "Atenção: o versionCode do APK ({target_code}) não é superior ao instalado ({installed_code})."
            ));
        }
    }
    None
}
