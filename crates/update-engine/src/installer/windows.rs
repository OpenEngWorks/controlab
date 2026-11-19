//! Windows NSIS installer integration.
//!
//! Launches the verified NSIS installer directly (no `cmd /C`), preserves the existing
//! installation directory and user preferences (`%APPDATA%\controlab-native`), passes
//! `/WAITPID=<pid>` and `/RELAUNCH` so the installer waits for controlled exit and
//! relaunches ControLAB, and NEVER attempts to bypass Windows UAC.

use crate::installer::InstallOutcome;
use crate::platform::EnvironmentInfo;
use crate::state::UpdateError;
use std::fs;
use std::path::Path;
use std::process::Command;

/// Builds the NSIS command arguments deterministically (independently testable on all platforms).
pub fn build_nsis_args(pid: u32, install_dir: Option<&Path>) -> Vec<String> {
    let mut args = vec![format!("/WAITPID={pid}"), "/RELAUNCH".to_owned()];
    // NSIS requires `/D=<path>` to be the very last argument and unquoted.
    if let Some(dir) = install_dir {
        let text = dir.to_string_lossy();
        if !text.is_empty() && !text.contains('\n') && !text.contains('\r') {
            args.push(format!("/D={text}"));
        }
    }
    args
}

/// Launches the verified Windows NSIS installer and signals the app to save and exit cleanly.
pub fn install_windows(
    env: &EnvironmentInfo,
    verified_exe: &Path,
) -> Result<InstallOutcome, UpdateError> {
    let canonical = fs::canonicalize(verified_exe)
        .map_err(|err| UpdateError::Io(format!("Instalador Windows não encontrado: {err}")))?;

    let ext_ok = canonical
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    if !ext_ok {
        return Err(UpdateError::InstallFailed(
            "O arquivo selecionado para Windows não é um instalador .exe válido.".into(),
        ));
    }

    let args = build_nsis_args(std::process::id(), env.install_dir.as_deref());
    let mut cmd = Command::new(&canonical);
    cmd.args(&args);

    cmd.spawn().map_err(|err| {
        UpdateError::InstallFailed(format!(
            "Não foi possível iniciar o instalador NSIS do ControLAB: {err}"
        ))
    })?;

    Ok(InstallOutcome::ExitForExternalUpdate {
        message: "Instalador NSIS iniciado. O ControLAB será encerrado para concluir a atualização e reiniciar automaticamente.".into(),
    })
}
