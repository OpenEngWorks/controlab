//! Streaming installer downloader with real-time progress, incremental SHA-256,
//! exact size validation, redirect host verification, cancellation and safe temp cleanup.

use crate::github::{USER_AGENT, build_agent, classify_ureq_error, resolve_redirect};
use crate::security::{
    IntegrityStatus, UrlPolicy, is_valid_sha256_hex, validate_download_url, validate_filename,
};
use crate::selector::SelectedArtifact;
use crate::state::UpdateError;
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const MAX_REDIRECTS: usize = 6;
const MAX_INSTALLER_BYTES: u64 = 512 * 1024 * 1024;
const CHUNK_SIZE: usize = 64 * 1024;
static NEXT_PART_ID: AtomicUsize = AtomicUsize::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub speed_bps: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadedArtifact {
    pub path: PathBuf,
    pub integrity: IntegrityStatus,
    pub size: u64,
    pub sha256: String,
}

/// Returns the default temporary cache directory for downloaded installers.
pub fn default_cache_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("controlab-updates")
}

/// Safely removes stale `.part` files left behind by interrupted downloads.
pub fn cleanup_stale_partials(cache_dir: &Path) {
    let staging = cache_dir.join("staging");
    let Ok(entries) = fs::read_dir(&staging) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "part") {
            let _ = fs::remove_file(path);
        }
    }
}

/// Downloads `artifact` to `cache_dir/verified/<version>/<filename>`, verifying size and SHA-256.
pub fn download_and_verify(
    artifact: &SelectedArtifact,
    version: &str,
    cache_dir: &Path,
    url_policy: &UrlPolicy,
    timeout: Duration,
    cancel: &Arc<AtomicBool>,
    mut on_progress: impl FnMut(DownloadProgress),
) -> Result<DownloadedArtifact, UpdateError> {
    validate_filename(&artifact.filename).map_err(UpdateError::InvalidMetadata)?;
    validate_download_url(&artifact.url, url_policy).map_err(UpdateError::UnauthorizedUrl)?;
    if artifact.size > MAX_INSTALLER_BYTES {
        return Err(UpdateError::InvalidMetadata(format!(
            "Tamanho declarado ({}) excede o limite de segurança.",
            artifact.size
        )));
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(UpdateError::Cancelled);
    }

    let staging_dir = cache_dir.join("staging");
    let verified_dir = cache_dir
        .join("verified")
        .join(sanitize_version_dir(version));
    fs::create_dir_all(&staging_dir).map_err(|err| {
        UpdateError::Io(format!(
            "Não foi possível criar diretório temporário: {err}"
        ))
    })?;
    fs::create_dir_all(&verified_dir).map_err(|err| {
        UpdateError::Io(format!("Não foi possível criar diretório de cache: {err}"))
    })?;

    let final_path = verified_dir.join(&artifact.filename);

    // If an already-downloaded file exists and passes SHA-256 + size verification, reuse it!
    if final_path.is_file()
        && let Some(expected_sha) = artifact.sha256.as_deref()
        && let Ok(integrity @ IntegrityStatus::Verified { .. }) =
            crate::security::verify_file_integrity(
                &final_path,
                expected_sha,
                (artifact.size > 0).then_some(artifact.size),
            )
    {
        let size = fs::metadata(&final_path)
            .map(|m| m.len())
            .unwrap_or(artifact.size);
        on_progress(DownloadProgress {
            downloaded_bytes: size,
            total_bytes: size,
            speed_bps: 0,
        });
        return Ok(DownloadedArtifact {
            path: final_path,
            integrity,
            size,
            sha256: expected_sha.to_ascii_lowercase(),
        });
    }

    let part_path = staging_dir.join(format!(
        "{}.{}.{}.part",
        artifact.filename,
        std::process::id(),
        NEXT_PART_ID.fetch_add(1, Ordering::Relaxed)
    ));
    let cleanup = TempFileGuard(Some(part_path.clone()));

    let mut response = open_checked_stream(&artifact.url, url_policy, timeout)?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(match status {
            403 => UpdateError::HttpForbidden("Acesso negado ao baixar instalador.".into()),
            404 => UpdateError::HttpNotFound("Instalador não encontrado na release.".into()),
            429 => UpdateError::RateLimited {
                retry_after_secs: None,
            },
            _ => UpdateError::HttpStatus {
                status,
                detail: "Falha ao baixar instalador.".into(),
            },
        });
    }

    let content_length = response
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());

    if let Some(cl) = content_length {
        if cl > MAX_INSTALLER_BYTES {
            return Err(UpdateError::InvalidMetadata(
                "Content-Length excede o limite de segurança.".into(),
            ));
        }
        if artifact.size > 0 && cl != artifact.size {
            return Err(UpdateError::IntegrityMismatch(format!(
                "Content-Length ({cl} bytes) diverge do tamanho esperado ({} bytes).",
                artifact.size
            )));
        }
    }

    let expected_total = if artifact.size > 0 {
        artifact.size
    } else {
        content_length.unwrap_or(0)
    };

    let mut file = File::create(&part_path)
        .map_err(|err| classify_io_write_error("Não foi possível criar arquivo temporário", err))?;

    let mut reader = response.body_mut().as_reader();
    let mut hasher = Sha256::new();
    let mut buf = [0u8; CHUNK_SIZE];
    let mut downloaded = 0u64;
    let started = Instant::now();
    let mut last_report = Instant::now();

    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(UpdateError::Cancelled);
        }
        let n = reader.read(&mut buf).map_err(|err| {
            if cancel.load(Ordering::Relaxed) {
                UpdateError::Cancelled
            } else {
                UpdateError::Offline(format!("Download interrompido: {err}"))
            }
        })?;
        if n == 0 {
            break;
        }
        downloaded = downloaded.saturating_add(n as u64);
        if downloaded > MAX_INSTALLER_BYTES {
            return Err(UpdateError::IntegrityMismatch(
                "Download excedeu o tamanho máximo permitido.".into(),
            ));
        }
        if artifact.size > 0 && downloaded > artifact.size {
            return Err(UpdateError::IntegrityMismatch(format!(
                "Arquivo baixado excedeu o tamanho esperado ({} bytes).",
                artifact.size
            )));
        }
        file.write_all(&buf[..n])
            .map_err(|err| classify_io_write_error("Falha ao gravar arquivo baixado", err))?;
        hasher.update(&buf[..n]);

        if last_report.elapsed() >= Duration::from_millis(80) || downloaded == expected_total {
            let elapsed = started.elapsed().as_secs_f64().max(0.001);
            let speed_bps = (downloaded as f64 / elapsed) as u64;
            on_progress(DownloadProgress {
                downloaded_bytes: downloaded,
                total_bytes: expected_total,
                speed_bps,
            });
            last_report = Instant::now();
        }
    }

    file.flush()
        .map_err(|err| classify_io_write_error("Falha ao sincronizar arquivo baixado", err))?;
    drop(file);

    if downloaded == 0 {
        return Err(UpdateError::IntegrityMismatch(
            "Download vazio (0 bytes recebidos).".into(),
        ));
    }
    if artifact.size > 0 && downloaded != artifact.size {
        return Err(UpdateError::IntegrityMismatch(format!(
            "Download incompleto: esperado {} bytes, recebido {downloaded} bytes.",
            artifact.size
        )));
    }
    if let Some(cl) = content_length
        && downloaded != cl
    {
        return Err(UpdateError::IntegrityMismatch(format!(
            "Download truncado: Content-Length {cl} bytes, recebido {downloaded} bytes."
        )));
    }

    let actual_sha256 = hex::encode(hasher.finalize());
    let integrity = match artifact.sha256.as_deref() {
        Some(expected) => {
            let expected_lower = expected.trim().to_ascii_lowercase();
            if !is_valid_sha256_hex(&expected_lower) {
                return Err(UpdateError::InvalidMetadata(
                    "Digest SHA-256 esperado na release é inválido.".into(),
                ));
            }
            if actual_sha256 != expected_lower {
                return Err(UpdateError::IntegrityMismatch(format!(
                    "SHA-256 divergente (esperado {expected_lower}, obtido {actual_sha256})."
                )));
            }
            IntegrityStatus::Verified {
                sha256: actual_sha256.clone(),
                size: downloaded,
            }
        }
        None => IntegrityStatus::Unavailable,
    };

    // Move verified artifact into its final slot atomically (replace if stale).
    if final_path.exists() {
        let _ = fs::remove_file(&final_path);
    }
    if let Err(_rename_err) = fs::rename(&part_path, &final_path) {
        fs::copy(&part_path, &final_path)
            .map_err(|err| classify_io_write_error("Falha ao mover instalador verificado", err))?;
        let _ = fs::remove_file(&part_path);
    }
    // Disarm cleanup guard only after the file has safely moved out of staging.
    cleanup.disarm();

    let elapsed = started.elapsed().as_secs_f64().max(0.001);
    on_progress(DownloadProgress {
        downloaded_bytes: downloaded,
        total_bytes: downloaded,
        speed_bps: (downloaded as f64 / elapsed) as u64,
    });

    Ok(DownloadedArtifact {
        path: final_path,
        integrity,
        size: downloaded,
        sha256: actual_sha256,
    })
}

fn open_checked_stream(
    url: &str,
    url_policy: &UrlPolicy,
    timeout: Duration,
) -> Result<ureq::http::Response<ureq::Body>, UpdateError> {
    // Downloads may take longer than metadata lookups; allow generous global timeout for large installers.
    let download_timeout = timeout.max(Duration::from_secs(300));
    let agent = build_agent(download_timeout, url_policy.require_https);
    let mut current_url = url.to_owned();
    for _ in 0..=MAX_REDIRECTS {
        validate_download_url(&current_url, url_policy).map_err(UpdateError::UnauthorizedUrl)?;
        let response = agent
            .get(&current_url)
            .header("Accept", "application/octet-stream")
            .header("User-Agent", USER_AGENT)
            .call()
            .map_err(classify_ureq_error)?;
        let status = response.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let Some(loc) = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned)
            else {
                return Err(UpdateError::InvalidMetadata(
                    "Redirecionamento sem cabeçalho Location durante download.".into(),
                ));
            };
            let next_url = resolve_redirect(&current_url, &loc)?;
            validate_download_url(&next_url, url_policy).map_err(UpdateError::UnauthorizedUrl)?;
            current_url = next_url;
            continue;
        }
        return Ok(response);
    }
    Err(UpdateError::InvalidMetadata(
        "Número máximo de redirecionamentos excedido ao baixar instalador.".into(),
    ))
}

fn sanitize_version_dir(version: &str) -> String {
    let cleaned: String = version
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "latest".into()
    } else {
        cleaned
    }
}

fn classify_io_write_error(prefix: &str, err: std::io::Error) -> UpdateError {
    let msg = err.to_string();
    let lower = msg.to_ascii_lowercase();
    if lower.contains("no space left")
        || lower.contains("disk full")
        || lower.contains("not enough space")
        || err.raw_os_error() == Some(28)
    {
        UpdateError::InsufficientStorage(format!("{prefix}: {msg}"))
    } else {
        UpdateError::Io(format!("{prefix}: {msg}"))
    }
}

struct TempFileGuard(Option<PathBuf>);
impl TempFileGuard {
    fn disarm(mut self) {
        self.0 = None;
    }
}
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = fs::remove_file(path);
        }
    }
}
