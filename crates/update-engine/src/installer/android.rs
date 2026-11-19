//! Android PackageInstaller bridge abstraction and preflight validation.
//!
//! Keeps `controlab-updater` free of JNI/unsafe code so every Android edge case
//! (missing `REQUEST_INSTALL_PACKAGES` authorization, signature mismatch, downgrade,
//! incompatible ABI, storage exhaustion, user cancellation) is deterministically testable
//! on host as well as wired to real Android `PackageInstaller` sessions via `native/src/android/updater.rs`.

use crate::installer::InstallOutcome;
use crate::platform::EnvironmentInfo;
use crate::selector::SelectedArtifact;
use crate::state::UpdateError;
use std::path::Path;

pub const ANDROID_APPLICATION_ID: &str = "br.com.enthony.lgrstudio";

/// Pre-installation inspection of a downloaded APK via Android's `PackageManager.getPackageArchiveInfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApkInspection {
    pub package_name: String,
    pub version_name: String,
    pub version_code: u64,
    pub signing_cert_sha256: Option<String>,
    pub signature_matches_installed: bool,
    pub compatible_abi: bool,
}

/// Immediate status returned when committing a `PackageInstaller.Session`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AndroidSessionStart {
    Committed { session_id: i32 },
    PermissionRequired,
    InsufficientStorage(String),
}

/// Asynchronous status delivered by Android's `UpdateInstallReceiver` broadcast receiver.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AndroidInstallStatus {
    PendingUserAction,
    Success,
    Cancelled,
    Conflict(String),
    Incompatible(String),
    Storage(String),
    Invalid(String),
    Blocked(String),
    Failure(String),
}

/// Native Android bridge implemented via JNI in `controlab-native` (`native/src/android/updater.rs`).
pub trait AndroidInstallBridge: Send + Sync {
    fn can_request_package_installs(&self) -> bool;
    fn open_unknown_sources_settings(&self) -> Result<(), String>;
    fn inspect_apk(&self, apk_path: &Path) -> Result<ApkInspection, String>;
    fn start_session_install(&self, apk_path: &Path) -> Result<AndroidSessionStart, String>;
    fn poll_install_status(&self) -> Option<AndroidInstallStatus>;
}

/// Runs preflight checks (permissions, package ID, versionCode, signing certificate, ABI)
/// and commits an Android `PackageInstaller` session.
pub fn install_android(
    env: &EnvironmentInfo,
    artifact: &SelectedArtifact,
    verified_apk: &Path,
    bridge: Option<&dyn AndroidInstallBridge>,
) -> Result<InstallOutcome, UpdateError> {
    let Some(bridge) = bridge else {
        return Ok(InstallOutcome::ManualFallback {
            verified_path: verified_apk.to_path_buf(),
            instructions: format!(
                "Bridge Android indisponível neste ambiente. APK verificado salvo em: {}",
                verified_apk.display()
            ),
        });
    };

    if !bridge.can_request_package_installs() {
        return Err(UpdateError::PermissionRequired(
            "Autorize o ControLAB a instalar aplicativos de fontes externas nas Configurações do Android e tente novamente.".into(),
        ));
    }

    let inspection = bridge.inspect_apk(verified_apk).map_err(|err| {
        UpdateError::InstallFailed(format!(
            "Não foi possível validar o APK baixado antes da instalação: {err}"
        ))
    })?;

    if inspection.package_name != ANDROID_APPLICATION_ID {
        return Err(UpdateError::InstallFailed(format!(
            "APK rejeitado: applicationId '{}' diverge de '{ANDROID_APPLICATION_ID}'.",
            inspection.package_name
        )));
    }

    if !inspection.compatible_abi {
        return Err(UpdateError::NoCompatibleArtifact(
            "O APK baixado não contém bibliotecas nativas compatíveis com a arquitetura deste dispositivo Android.".into(),
        ));
    }

    if let Some(installed_code) = env.android_version_code
        && inspection.version_code <= installed_code
    {
        return Err(UpdateError::DowngradeBlocked {
            current: format!("versionCode {installed_code}"),
            candidate: format!(
                "{} (versionCode {})",
                inspection.version_name, inspection.version_code
            ),
        });
    }

    if !inspection.signature_matches_installed {
        return Err(UpdateError::SignatureConflict(
            "O APK baixado foi assinado com um certificado diferente do aplicativo atualmente instalado. O Android bloqueia atualização direta entre chaves distintas. Exporte seus scripts e preferências antes de desinstalar a versão antiga.".into(),
        ));
    }

    if let (Some(expected_cert), Some(actual_cert)) = (
        artifact.android_cert_sha256.as_deref(),
        inspection.signing_cert_sha256.as_deref(),
    ) && !expected_cert.eq_ignore_ascii_case(actual_cert)
    {
        return Err(UpdateError::SignatureConflict(format!(
            "O certificado do APK ({actual_cert}) diverge do certificado declarado no manifesto ({expected_cert})."
        )));
    }

    match bridge
        .start_session_install(verified_apk)
        .map_err(UpdateError::InstallFailed)?
    {
        AndroidSessionStart::Committed { session_id } => {
            Ok(InstallOutcome::HandedOffToAndroidSystem {
                message: format!(
                    "Sessão de instalação Android (#{session_id}) enviada ao instalador do sistema. Confirme a atualização na janela do Android."
                ),
            })
        }
        AndroidSessionStart::PermissionRequired => Err(UpdateError::PermissionRequired(
            "Permissão para instalar aplicativos de fontes externas necessária nas Configurações do Android.".into(),
        )),
        AndroidSessionStart::InsufficientStorage(detail) => {
            Err(UpdateError::InsufficientStorage(detail))
        }
    }
}

/// Converts an asynchronous `AndroidInstallStatus` broadcast into a structured `UpdateError` (if failed).
pub fn status_to_error(status: &AndroidInstallStatus) -> Option<UpdateError> {
    match status {
        AndroidInstallStatus::PendingUserAction | AndroidInstallStatus::Success => None,
        AndroidInstallStatus::Cancelled => Some(UpdateError::Cancelled),
        AndroidInstallStatus::Conflict(msg) => {
            Some(UpdateError::SignatureConflict(if msg.is_empty() {
                "Conflito de assinatura ou pacote durante a instalação Android.".into()
            } else {
                msg.clone()
            }))
        }
        AndroidInstallStatus::Incompatible(msg) => {
            Some(UpdateError::NoCompatibleArtifact(if msg.is_empty() {
                "APK incompatível com este dispositivo ou versão do Android.".into()
            } else {
                msg.clone()
            }))
        }
        AndroidInstallStatus::Storage(msg) => {
            Some(UpdateError::InsufficientStorage(if msg.is_empty() {
                "Armazenamento insuficiente no dispositivo Android.".into()
            } else {
                msg.clone()
            }))
        }
        AndroidInstallStatus::Invalid(msg) => Some(UpdateError::InstallFailed(format!(
            "APK inválido ou corrompido: {msg}"
        ))),
        AndroidInstallStatus::Blocked(msg) => Some(UpdateError::InstallFailed(format!(
            "Instalação bloqueada pelas políticas do dispositivo Android: {msg}"
        ))),
        AndroidInstallStatus::Failure(msg) => Some(UpdateError::InstallFailed(if msg.is_empty() {
            "O instalador do Android relatou uma falha inesperada.".into()
        } else {
            msg.clone()
        })),
    }
}
