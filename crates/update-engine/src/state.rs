//! Explicit updater state machine, structured error taxonomy and release summary models.

use crate::security::{IntegrityStatus, SignatureStatus};
use crate::selector::SelectedArtifact;
use crate::version::Channel;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;

/// Complete metadata for a discovered newer release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvailableUpdate {
    pub version: String,
    pub tag: String,
    pub published_at: String,
    pub published_date_br: String,
    pub release_url: String,
    pub release_notes: String,
    pub channel: Channel,
    pub artifact: Option<SelectedArtifact>,
    pub signature: SignatureStatus,
    pub integrity: IntegrityStatus,
    /// Optional compatibility warning (e.g., Android signing certificate change from legacy debug key).
    pub compatibility_warning: Option<String>,
}

/// Failure phase for clear diagnostics and recovery actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FailureStage {
    Check,
    Download,
    Verify,
    Install,
}

/// Categorized updater errors with explicit user-facing Portuguese messages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateError {
    Offline(String),
    DnsError(String),
    TlsError(String),
    Timeout(String),
    RateLimited { retry_after_secs: Option<u64> },
    HttpForbidden(String),
    HttpNotFound(String),
    HttpStatus { status: u16, detail: String },
    InvalidMetadata(String),
    NoCompatibleArtifact(String),
    DowngradeBlocked { current: String, candidate: String },
    UnauthorizedUrl(String),
    IntegrityMismatch(String),
    SignatureInvalid(String),
    UnsignedNotAllowed(String),
    Cancelled,
    InsufficientStorage(String),
    PermissionRequired(String),
    SignatureConflict(String),
    InstallFailed(String),
    Io(String),
}

impl UpdateError {
    pub fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::Offline(_)
                | Self::DnsError(_)
                | Self::Timeout(_)
                | Self::RateLimited { .. }
                | Self::HttpStatus {
                    status: 500..=599,
                    ..
                }
                | Self::Cancelled
                | Self::PermissionRequired(_)
        )
    }

    pub fn user_message_pt_br(&self) -> String {
        match self {
            Self::Offline(detail) => format!(
                "Sem conexão com a internet ou servidor inacessível ({detail}). Verifique sua rede e tente novamente."
            ),
            Self::DnsError(detail) => format!(
                "Falha ao resolver o endereço do servidor de atualizações (DNS: {detail})."
            ),
            Self::TlsError(detail) => format!(
                "Falha na verificação TLS/certificado HTTPS ({detail}). Verifique a data/hora do dispositivo e sua rede."
            ),
            Self::Timeout(detail) => format!(
                "Tempo limite esgotado ao comunicar com o servidor de atualizações ({detail})."
            ),
            Self::RateLimited { retry_after_secs } => match retry_after_secs {
                Some(secs) => format!(
                    "Limite de requisições da API do GitHub atingido temporariamente. Tente novamente em cerca de {} min.",
                    (*secs).div_ceil(60)
                ),
                None => "Limite de requisições da API do GitHub atingido temporariamente. Tente novamente mais tarde.".into(),
            },
            Self::HttpForbidden(detail) => format!("Acesso negado pelo servidor (HTTP 403): {detail}"),
            Self::HttpNotFound(detail) => format!("Nenhuma release estável encontrada (HTTP 404): {detail}"),
            Self::HttpStatus { status, detail } => {
                if detail.is_empty() {
                    format!("O servidor retornou HTTP {status}.")
                } else {
                    format!("O servidor retornou HTTP {status}: {detail}")
                }
            }
            Self::InvalidMetadata(detail) => {
                format!("Metadados de atualização inválidos ou incompletos: {detail}")
            }
            Self::NoCompatibleArtifact(detail) => {
                format!("Esta release não contém um instalador compatível com o seu sistema: {detail}")
            }
            Self::DowngradeBlocked { current, candidate } => format!(
                "Downgrade bloqueado: a versão ofertada (v{candidate}) é anterior à instalada (v{current})."
            ),
            Self::UnauthorizedUrl(detail) => {
                format!("URL de download rejeitada pela política de segurança: {detail}")
            }
            Self::IntegrityMismatch(detail) => {
                format!("Verificação de integridade SHA-256 falhou (arquivo corrompido ou adulterado): {detail}")
            }
            Self::SignatureInvalid(detail) => {
                format!("Verificação de assinatura digital Ed25519 falhou: {detail}")
            }
            Self::UnsignedNotAllowed(detail) => detail.clone(),
            Self::Cancelled => "Operação de atualização cancelada pelo usuário.".into(),
            Self::InsufficientStorage(detail) => {
                format!("Espaço em armazenamento insuficiente para baixar ou instalar a atualização: {detail}")
            }
            Self::PermissionRequired(detail) => detail.clone(),
            Self::SignatureConflict(detail) => format!(
                "Assinatura incompatível com a instalação atual: {detail}"
            ),
            Self::InstallFailed(detail) => format!("Falha ao instalar a atualização: {detail}"),
            Self::Io(detail) => format!("Erro de leitura/escrita durante a atualização: {detail}"),
        }
    }
}

impl fmt::Display for UpdateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.user_message_pt_br())
    }
}

/// Explicit updater lifecycle state machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdaterState {
    Idle,
    Checking,
    UpToDate {
        current_version: String,
        checked_at_unix: u64,
    },
    Available(Box<AvailableUpdate>),
    Downloading {
        update: Box<AvailableUpdate>,
        downloaded_bytes: u64,
        total_bytes: u64,
        speed_bps: u64,
        auto_install: bool,
    },
    Verifying {
        update: Box<AvailableUpdate>,
        auto_install: bool,
    },
    ReadyToInstall {
        update: Box<AvailableUpdate>,
        file_path: PathBuf,
        integrity: IntegrityStatus,
        signature: SignatureStatus,
    },
    Installing {
        update: Box<AvailableUpdate>,
        file_path: PathBuf,
        message: String,
    },
    Completed {
        version: String,
        restart_required: bool,
        message: String,
    },
    Failed {
        stage: FailureStage,
        error: UpdateError,
        retryable: bool,
        fallback_file: Option<PathBuf>,
        release_url: Option<String>,
        manual_instructions: Option<String>,
        needs_unknown_sources_permission: bool,
    },
}

impl UpdaterState {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Idle => "Idle",
            Self::Checking => "Checking",
            Self::UpToDate { .. } => "UpToDate",
            Self::Available(_) => "Available",
            Self::Downloading { .. } => "Downloading",
            Self::Verifying { .. } => "Verifying",
            Self::ReadyToInstall { .. } => "ReadyToInstall",
            Self::Installing { .. } => "Installing",
            Self::Completed { .. } => "Completed",
            Self::Failed { .. } => "Failed",
        }
    }

    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Checking
                | Self::Downloading { .. }
                | Self::Verifying { .. }
                | Self::Installing { .. }
        )
    }

    /// Validates whether a state transition from `self` to `next` is legal in the updater lifecycle.
    pub fn can_transition_to(&self, next: &Self) -> bool {
        matches!(
            (self, next),
            // Any non-busy state (or Failed/Completed/UpToDate/Available/ReadyToInstall) can start a fresh check or reset to Idle.
            (_, Self::Idle)
                | (
                    Self::Idle
                        | Self::UpToDate { .. }
                        | Self::Available(_)
                        | Self::ReadyToInstall { .. }
                        | Self::Completed { .. }
                        | Self::Failed { .. },
                    Self::Checking
                )
                // Check outcomes
                | (
                    Self::Checking,
                    Self::UpToDate { .. } | Self::Available(_) | Self::Failed { .. }
                )
                // Download start & progress
                | (
                    Self::Available(_) | Self::ReadyToInstall { .. } | Self::Failed { .. },
                    Self::Downloading { .. }
                )
                | (Self::Downloading { .. }, Self::Downloading { .. })
                // Download -> Verifying | Failed | Available (cancel)
                | (
                    Self::Downloading { .. },
                    Self::Verifying { .. } | Self::Failed { .. } | Self::Available(_)
                )
                // A confirmed automatic update continues directly to the native installer.
                | (Self::Verifying { auto_install: true, .. }, Self::Installing { .. })
                // Verifying -> ReadyToInstall | Failed
                | (
                    Self::Verifying { .. },
                    Self::ReadyToInstall { .. } | Self::Failed { .. }
                )
                // ReadyToInstall -> Installing | Failed
                | (
                    Self::ReadyToInstall { .. },
                    Self::Installing { .. } | Self::Failed { .. }
                )
                // Installing -> Completed | Failed | ReadyToInstall (e.g. cancelled system prompt)
                | (
                    Self::Installing { .. },
                    Self::Completed { .. } | Self::Failed { .. } | Self::ReadyToInstall { .. }
                )
        )
    }
}

/// Formats bytes into a concise human-readable string (`15,4 MB`).
pub fn format_bytes_pt_br(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB).replace('.', ",")
    } else if b >= MB {
        format!("{:.1} MB", b / MB).replace('.', ",")
    } else if b >= KB {
        format!("{:.1} KB", b / KB).replace('.', ",")
    } else {
        format!("{bytes} B")
    }
}
