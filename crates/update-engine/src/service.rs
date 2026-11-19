//! Non-blocking background updater service driving the state machine off the GUI thread.

use crate::downloader::{cleanup_stale_partials, default_cache_dir, download_and_verify};
use crate::github::{CheckConfig, CheckResult, UpdateCheckCache, check_for_updates};
use crate::installer::android::{AndroidInstallBridge, AndroidInstallStatus, status_to_error};
use crate::installer::{InstallOutcome, InstallRequest, install_verified};
use crate::security::{IntegrityStatus, SignatureStatus};
use crate::state::{AvailableUpdate, FailureStage, UpdateError, UpdaterState};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

/// Commands sent from the UI thread to the background updater worker.
#[derive(Debug, Clone)]
pub enum UpdateCommand {
    Check {
        cache: Option<UpdateCheckCache>,
    },
    Download {
        update: AvailableUpdate,
        auto_install: bool,
    },
    Install {
        update: AvailableUpdate,
        file_path: PathBuf,
        integrity: IntegrityStatus,
        signature: SignatureStatus,
    },
    Reset,
}

/// Events emitted asynchronously from the worker back to the UI thread.
#[derive(Debug, Clone)]
pub enum UpdateEvent {
    StateChanged(UpdaterState),
    CacheUpdated(Box<UpdateCheckCache>),
    RequestAppExit { message: String },
}

/// Configuration for `UpdateService`.
pub struct ServiceConfig {
    pub check: CheckConfig,
    pub cache_dir: PathBuf,
    pub android_bridge: Option<Arc<dyn AndroidInstallBridge>>,
    pub on_wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl ServiceConfig {
    pub fn production(
        current_version: impl Into<String>,
        environment: crate::platform::EnvironmentInfo,
        cache_dir: Option<PathBuf>,
        android_bridge: Option<Arc<dyn AndroidInstallBridge>>,
        on_wake: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> Self {
        Self {
            check: CheckConfig::production(current_version, environment),
            cache_dir: cache_dir.unwrap_or_else(default_cache_dir),
            android_bridge,
            on_wake,
        }
    }
}

/// Asynchronous updater controller safe to own from the GUI struct.
pub struct UpdateService {
    tx: mpsc::Sender<UpdateCommand>,
    rx: mpsc::Receiver<UpdateEvent>,
    cancel: Arc<AtomicBool>,
    shutdown: Arc<AtomicBool>,
    android_bridge: Option<Arc<dyn AndroidInstallBridge>>,
    worker: Option<thread::JoinHandle<()>>,
    last_known_state: Arc<Mutex<UpdaterState>>,
}

impl UpdateService {
    pub fn start(config: ServiceConfig) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<UpdateCommand>();
        let (evt_tx, evt_rx) = mpsc::channel::<UpdateEvent>();
        let cancel = Arc::new(AtomicBool::new(false));
        let shutdown = Arc::new(AtomicBool::new(false));
        let last_known_state = Arc::new(Mutex::new(UpdaterState::Idle));

        let worker_cancel = cancel.clone();
        let worker_shutdown = shutdown.clone();
        let worker_state = last_known_state.clone();
        let android_bridge = config.android_bridge.clone();

        let worker = thread::Builder::new()
            .name("controlab-updater".into())
            .spawn(move || {
                cleanup_stale_partials(&config.cache_dir);
                let emit = |event: UpdateEvent| {
                    if let UpdateEvent::StateChanged(ref st) = event
                        && let Ok(mut guard) = worker_state.lock()
                    {
                        *guard = st.clone();
                    }
                    let _ = evt_tx.send(event);
                    if let Some(ref wake) = config.on_wake {
                        wake();
                    }
                };

                while !worker_shutdown.load(Ordering::Relaxed) {
                    let cmd = match cmd_rx.recv_timeout(std::time::Duration::from_millis(120)) {
                        Ok(cmd) => cmd,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };

                    worker_cancel.store(false, Ordering::Relaxed);
                    match cmd {
                        UpdateCommand::Reset => {
                            emit(UpdateEvent::StateChanged(UpdaterState::Idle));
                        }
                        UpdateCommand::Check { cache } => {
                            emit(UpdateEvent::StateChanged(UpdaterState::Checking));
                            match check_for_updates(&config.check, cache.as_ref()) {
                                Ok(outcome) => {
                                    emit(UpdateEvent::CacheUpdated(Box::new(outcome.cache)));
                                    match outcome.result {
                                        CheckResult::UpToDate {
                                            current_version,
                                            checked_at_unix,
                                        } => {
                                            emit(UpdateEvent::StateChanged(
                                                UpdaterState::UpToDate {
                                                    current_version,
                                                    checked_at_unix,
                                                },
                                            ));
                                        }
                                        CheckResult::Available(update) => {
                                            emit(UpdateEvent::StateChanged(
                                                UpdaterState::Available(update),
                                            ));
                                        }
                                    }
                                }
                                Err(error) => {
                                    emit(UpdateEvent::StateChanged(UpdaterState::Failed {
                                        stage: FailureStage::Check,
                                        retryable: error.is_retryable(),
                                        error,
                                        fallback_file: None,
                                        release_url: Some(format!(
                                            "{}/releases",
                                            config.check.repository_url
                                        )),
                                        manual_instructions: None,
                                        needs_unknown_sources_permission: false,
                                    }));
                                }
                            }
                        }
                        UpdateCommand::Download {
                            update,
                            auto_install,
                        } => {
                            run_download(&config, &worker_cancel, update, auto_install, &emit);
                        }
                        UpdateCommand::Install {
                            update,
                            file_path,
                            integrity,
                            signature,
                        } => {
                            run_install(&config, update, file_path, integrity, signature, &emit);
                        }
                    }
                }
            })
            .expect("controlab-updater worker thread");

        Self {
            tx: cmd_tx,
            rx: evt_rx,
            cancel,
            shutdown,
            android_bridge,
            worker: Some(worker),
            last_known_state,
        }
    }

    pub fn check(&self, cache: Option<UpdateCheckCache>) {
        self.cancel.store(false, Ordering::Relaxed);
        let _ = self.tx.send(UpdateCommand::Check { cache });
    }

    pub fn download(&self, update: AvailableUpdate, auto_install: bool) {
        self.cancel.store(false, Ordering::Relaxed);
        let _ = self.tx.send(UpdateCommand::Download {
            update,
            auto_install,
        });
    }

    pub fn install(
        &self,
        update: AvailableUpdate,
        file_path: PathBuf,
        integrity: IntegrityStatus,
        signature: SignatureStatus,
    ) {
        self.cancel.store(false, Ordering::Relaxed);
        let _ = self.tx.send(UpdateCommand::Install {
            update,
            file_path,
            integrity,
            signature,
        });
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn reset(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        let _ = self.tx.send(UpdateCommand::Reset);
    }

    /// Opens Android's "Install unknown apps" settings screen when running on Android.
    pub fn open_android_unknown_sources(&self) -> Result<(), String> {
        let Some(ref bridge) = self.android_bridge else {
            return Err("Disponível apenas no Android.".into());
        };
        bridge.open_unknown_sources_settings()
    }

    /// Non-blocking poll for worker events and asynchronous Android PackageInstaller broadcasts.
    pub fn poll(&self) -> Vec<UpdateEvent> {
        let mut events = Vec::new();
        while let Ok(evt) = self.rx.try_recv() {
            events.push(evt);
        }
        if let Some(ref bridge) = self.android_bridge
            && let Some(status) = bridge.poll_install_status()
        {
            let current = self
                .last_known_state
                .lock()
                .ok()
                .map(|g| g.clone())
                .unwrap_or(UpdaterState::Idle);
            match status {
                AndroidInstallStatus::PendingUserAction => {}
                AndroidInstallStatus::Success => {
                    let version = match &current {
                        UpdaterState::Installing { update, .. } => update.version.clone(),
                        _ => String::new(),
                    };
                    let next = UpdaterState::Completed {
                        version,
                        restart_required: false,
                        message: "Atualização concluída pelo instalador do Android.".into(),
                    };
                    if let Ok(mut g) = self.last_known_state.lock() {
                        *g = next.clone();
                    }
                    events.push(UpdateEvent::StateChanged(next));
                }
                other => {
                    if let Some(error) = status_to_error(&other) {
                        let (fallback_file, release_url) = match &current {
                            UpdaterState::Installing {
                                update, file_path, ..
                            } => (Some(file_path.clone()), Some(update.release_url.clone())),
                            _ => (None, None),
                        };
                        let next = UpdaterState::Failed {
                            stage: FailureStage::Install,
                            retryable: error.is_retryable(),
                            needs_unknown_sources_permission: matches!(
                                error,
                                UpdateError::PermissionRequired(_)
                            ),
                            error,
                            fallback_file,
                            release_url,
                            manual_instructions: None,
                        };
                        if let Ok(mut g) = self.last_known_state.lock() {
                            *g = next.clone();
                        }
                        events.push(UpdateEvent::StateChanged(next));
                    }
                }
            }
        }
        events
    }
}

impl Drop for UpdateService {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.shutdown.store(true, Ordering::Relaxed);
        #[cfg(not(target_os = "android"))]
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
        #[cfg(target_os = "android")]
        let _ = self.worker.take();
    }
}

fn run_download(
    config: &ServiceConfig,
    cancel: &Arc<AtomicBool>,
    update: AvailableUpdate,
    auto_install: bool,
    emit: &dyn Fn(UpdateEvent),
) {
    let Some(artifact) = update.artifact.clone() else {
        emit(UpdateEvent::StateChanged(UpdaterState::Failed {
            stage: FailureStage::Download,
            error: UpdateError::NoCompatibleArtifact(format!(
                "Nenhum pacote compatível com {}.",
                config.check.environment.summary_badge()
            )),
            retryable: false,
            fallback_file: None,
            release_url: Some(update.release_url.clone()),
            manual_instructions: None,
            needs_unknown_sources_permission: false,
        }));
        return;
    };

    if auto_install
        && let Err(reason) = config.check.authenticity.authorize_install(
            &IntegrityStatus::Verified {
                sha256: String::new(),
                size: 0,
            },
            &update.signature,
        )
    {
        let err = match update.signature {
            SignatureStatus::UnsignedLegacy => UpdateError::UnsignedNotAllowed(reason),
            _ => UpdateError::SignatureInvalid(reason),
        };
        emit(UpdateEvent::StateChanged(UpdaterState::Failed {
            stage: FailureStage::Verify,
            retryable: false,
            error: err,
            fallback_file: None,
            release_url: Some(update.release_url.clone()),
            manual_instructions: None,
            needs_unknown_sources_permission: false,
        }));
        return;
    }

    emit(UpdateEvent::StateChanged(UpdaterState::Downloading {
        update: Box::new(update.clone()),
        downloaded_bytes: 0,
        total_bytes: artifact.size,
        speed_bps: 0,
        auto_install,
    }));

    let download_result = download_and_verify(
        &artifact,
        &update.version,
        &config.cache_dir,
        &config.check.url_policy,
        config.check.timeout,
        cancel,
        |progress| {
            emit(UpdateEvent::StateChanged(UpdaterState::Downloading {
                update: Box::new(update.clone()),
                downloaded_bytes: progress.downloaded_bytes,
                total_bytes: progress.total_bytes,
                speed_bps: progress.speed_bps,
                auto_install,
            }));
        },
    );

    match download_result {
        Ok(downloaded) => {
            emit(UpdateEvent::StateChanged(UpdaterState::Verifying {
                update: Box::new(update.clone()),
                auto_install,
            }));

            let mut verified_update = update.clone();
            verified_update.integrity = downloaded.integrity.clone();

            emit(UpdateEvent::StateChanged(UpdaterState::ReadyToInstall {
                update: Box::new(verified_update.clone()),
                file_path: downloaded.path.clone(),
                integrity: downloaded.integrity.clone(),
                signature: verified_update.signature.clone(),
            }));

            if auto_install {
                run_install(
                    config,
                    verified_update,
                    downloaded.path,
                    downloaded.integrity,
                    update.signature,
                    emit,
                );
            }
        }
        Err(UpdateError::Cancelled) => {
            emit(UpdateEvent::StateChanged(UpdaterState::Available(
                Box::new(update),
            )));
        }
        Err(error) => {
            let stage = if matches!(error, UpdateError::IntegrityMismatch(_)) {
                FailureStage::Verify
            } else {
                FailureStage::Download
            };
            emit(UpdateEvent::StateChanged(UpdaterState::Failed {
                stage,
                retryable: error.is_retryable(),
                error,
                fallback_file: None,
                release_url: Some(update.release_url.clone()),
                manual_instructions: None,
                needs_unknown_sources_permission: false,
            }));
        }
    }
}

fn run_install(
    config: &ServiceConfig,
    update: AvailableUpdate,
    file_path: PathBuf,
    integrity: IntegrityStatus,
    signature: SignatureStatus,
    emit: &dyn Fn(UpdateEvent),
) {
    let Some(artifact) = update.artifact.clone() else {
        emit(UpdateEvent::StateChanged(UpdaterState::Failed {
            stage: FailureStage::Install,
            error: UpdateError::NoCompatibleArtifact("Artefato ausente.".into()),
            retryable: false,
            fallback_file: Some(file_path),
            release_url: Some(update.release_url.clone()),
            manual_instructions: None,
            needs_unknown_sources_permission: false,
        }));
        return;
    };
    let expected_sha256 = match &integrity {
        IntegrityStatus::Verified { sha256, .. } => sha256.clone(),
        _ => artifact.sha256.clone().unwrap_or_default(),
    };

    emit(UpdateEvent::StateChanged(UpdaterState::Installing {
        update: Box::new(update.clone()),
        file_path: file_path.clone(),
        message: "Preparando e iniciando o instalador nativo...".into(),
    }));

    let req = InstallRequest {
        environment: &config.check.environment,
        artifact: &artifact,
        file_path: &file_path,
        expected_sha256: &expected_sha256,
        integrity: &integrity,
        signature: &signature,
        policy: &config.check.authenticity,
        android_bridge: config.android_bridge.clone(),
    };

    match install_verified(req) {
        Ok(InstallOutcome::Completed {
            restart_required,
            message,
        }) => {
            emit(UpdateEvent::StateChanged(UpdaterState::Completed {
                version: update.version,
                restart_required,
                message,
            }));
        }
        Ok(InstallOutcome::ExitForExternalUpdate { message }) => {
            emit(UpdateEvent::StateChanged(UpdaterState::Installing {
                update: Box::new(update),
                file_path,
                message: message.clone(),
            }));
            emit(UpdateEvent::RequestAppExit { message });
        }
        Ok(InstallOutcome::HandedOffToAndroidSystem { message }) => {
            emit(UpdateEvent::StateChanged(UpdaterState::Installing {
                update: Box::new(update),
                file_path,
                message,
            }));
        }
        Ok(InstallOutcome::ManualFallback {
            verified_path,
            instructions,
        }) => {
            emit(UpdateEvent::StateChanged(UpdaterState::Failed {
                stage: FailureStage::Install,
                error: UpdateError::InstallFailed(
                    "Instalação automática indisponível neste ambiente. O instalador verificado está pronto para instalação manual.".into(),
                ),
                retryable: false,
                fallback_file: Some(verified_path),
                release_url: Some(update.release_url),
                manual_instructions: Some(instructions),
                needs_unknown_sources_permission: false,
            }));
        }
        Err(UpdateError::Cancelled) => {
            emit(UpdateEvent::StateChanged(UpdaterState::ReadyToInstall {
                update: Box::new(update),
                file_path,
                integrity,
                signature,
            }));
        }
        Err(error) => {
            let needs_perm = matches!(error, UpdateError::PermissionRequired(_));
            emit(UpdateEvent::StateChanged(UpdaterState::Failed {
                stage: FailureStage::Install,
                retryable: error.is_retryable(),
                error,
                fallback_file: Some(file_path),
                release_url: Some(update.release_url),
                manual_instructions: None,
                needs_unknown_sources_permission: needs_perm,
            }));
        }
    }
}
