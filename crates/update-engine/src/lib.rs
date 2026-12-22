//! ControLAB cross-platform native updater engine (`controlab-updater`).
//!
//! Pure Rust implementation shared by desktop (Linux DEB/RPM/AppImage, Windows NSIS),
//! Android (APK + PackageInstaller JNI bridge) and `xtask` release tooling.

pub mod downloader;
pub mod github;
pub mod installer;
pub mod manifest;
pub mod platform;
pub mod security;
pub mod selector;
pub mod service;
pub mod state;
pub mod version;

pub use downloader::{
    DownloadProgress, DownloadedArtifact, cleanup_stale_partials, default_cache_dir,
};
pub use github::{
    CachedReleaseCheck, CheckConfig, CheckOutcome, CheckResult, DEFAULT_GITHUB_API_LATEST_URL,
    DEFAULT_REPOSITORY_URL, UpdateCheckCache, check_for_updates, now_unix_secs,
};
pub use installer::{InstallOutcome, InstallRequest, install_verified};
pub use manifest::{
    ArtifactSignatureInfo, CHECKSUMS_FILENAME, MANIFEST_FILENAME, MANIFEST_SCHEMA_VERSION,
    MANIFEST_SIGNATURE_FILENAME, ManifestArtifact, ManifestSignature, MinSystemRequirements,
    UpdateManifest, format_sha256sums, parse_sha256sums,
};
pub use platform::{
    Arch, ArtifactFormat, DetectionProbe, EnvironmentInfo, InstallFormat, Platform,
    detect_environment, detect_from_probe,
};
pub use security::{
    AuthenticityPolicy, GeneratedKeypair, IntegrityStatus, OFFICIAL_GITHUB_HOSTS, SignatureStatus,
    TrustedPublicKey, UrlPolicy, compute_key_id, generate_ed25519_keypair, is_valid_sha256_hex,
    parse_public_keys_spec, public_key_from_private_pkcs8, sha256_bytes, sha256_file,
    sign_manifest_bytes, validate_download_url, validate_filename, verify_file_integrity,
    verify_manifest_signature,
};
pub use selector::{
    ReleaseAssetInfo, SelectedArtifact, classify_filename, desired_artifact_format,
    select_from_github_assets, select_from_manifest,
};
pub use service::{ServiceConfig, UpdateCommand, UpdateEvent, UpdateService};
pub use state::{AvailableUpdate, FailureStage, UpdateError, UpdaterState, format_bytes_pt_br};
pub use version::{
    Channel, allowed_in_channel, android_version_code, format_date_br, is_downgrade, is_newer,
    parse_semver,
};

/// Minimum interval (in seconds) between automatic startup update checks (24 hours).
pub const AUTO_CHECK_INTERVAL_SECS: u64 = 24 * 60 * 60;

/// Returns `true` when an automatic startup check is due given the persisted timestamp.
pub fn should_auto_check(auto_enabled: bool, last_checked_unix: u64, now_unix: u64) -> bool {
    if !auto_enabled {
        return false;
    }
    now_unix.saturating_sub(last_checked_unix) >= AUTO_CHECK_INTERVAL_SECS
}
