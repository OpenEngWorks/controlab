//! Platform-specific native installers (Linux DEB/RPM/AppImage, Windows NSIS, Android PackageInstaller).

pub mod android;
pub mod linux;
pub mod windows;

use crate::platform::{EnvironmentInfo, Platform};
use crate::security::{AuthenticityPolicy, IntegrityStatus, SignatureStatus};
use crate::selector::SelectedArtifact;
use crate::state::UpdateError;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Result of invoking a platform installer after integrity and authenticity verification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallOutcome {
    /// Package manager finished in-place; user can restart ControLAB to run the new version.
    Completed {
        restart_required: bool,
        message: String,
    },
    /// External installer / AppImage swap helper launched; the app must save and exit cleanly.
    ExitForExternalUpdate { message: String },
    /// Handed off to Android's native PackageInstaller confirmation UI; app stays alive awaiting result.
    HandedOffToAndroidSystem { message: String },
    /// Automatic installation is unavailable in this environment; verified installer is ready for manual use.
    ManualFallback {
        verified_path: PathBuf,
        instructions: String,
    },
}

/// Request passed to the platform installer dispatcher.
pub struct InstallRequest<'a> {
    pub environment: &'a EnvironmentInfo,
    pub artifact: &'a SelectedArtifact,
    pub file_path: &'a Path,
    pub expected_sha256: &'a str,
    pub integrity: &'a IntegrityStatus,
    pub signature: &'a SignatureStatus,
    pub policy: &'a AuthenticityPolicy,
    pub android_bridge: Option<Arc<dyn android::AndroidInstallBridge>>,
}

/// Enforces security policy and dispatches to the platform-appropriate installer.
pub fn install_verified(req: InstallRequest<'_>) -> Result<InstallOutcome, UpdateError> {
    req.policy
        .authorize_install(req.integrity, req.signature)
        .map_err(|msg| match req.signature {
            SignatureStatus::Invalid { .. } | SignatureStatus::UntrustedKey { .. } => {
                UpdateError::SignatureInvalid(msg)
            }
            SignatureStatus::UnsignedLegacy => UpdateError::UnsignedNotAllowed(msg),
            SignatureStatus::Verified { .. } => UpdateError::IntegrityMismatch(msg),
        })?;

    // Re-verify file SHA-256 right before invoking the installer (TOCTOU defense-in-depth).
    crate::security::verify_file_integrity(
        req.file_path,
        req.expected_sha256,
        (req.artifact.size > 0).then_some(req.artifact.size),
    )
    .map_err(UpdateError::IntegrityMismatch)?;

    match req.environment.platform {
        Platform::Linux => {
            linux::install_linux(req.environment, req.file_path, req.expected_sha256)
        }
        Platform::Windows => windows::install_windows(req.environment, req.file_path),
        Platform::Android => android::install_android(
            req.environment,
            req.artifact,
            req.file_path,
            req.android_bridge.as_deref(),
        ),
        Platform::MacOs | Platform::Other => Ok(InstallOutcome::ManualFallback {
            verified_path: req.file_path.to_path_buf(),
            instructions: format!(
                "Instalação automática indisponível nesta plataforma. Instalador verificado em: {}",
                req.file_path.display()
            ),
        }),
    }
}
