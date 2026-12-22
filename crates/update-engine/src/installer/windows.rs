//! Windows NSIS installer integration.
//!
//! Launches the verified NSIS installer directly (no `cmd /C`), preserves the existing
//! installation directory and user preferences (`%APPDATA%\controlab-native`), passes
//! `/WAITPID=<pid>` and `/RELAUNCH` so the installer waits for controlled exit and
//! relaunches ControLAB, and NEVER attempts to bypass Windows UAC.

use crate::installer::InstallOutcome;
use crate::platform::{EnvironmentInfo, InstallFormat};
use crate::state::UpdateError;
use std::fs;
use std::path::Path;
use std::process::Command;

/// Builds the NSIS command arguments deterministically (independently testable on all platforms).
pub fn build_nsis_args(pid: u32, install_dir: Option<&Path>) -> Vec<String> {
    let wait = format!("/WAITPID={pid}");
    // Only replace a known installation. A portable executable may live in Downloads.
    if let Some(dir) = install_dir.and_then(Path::to_str) {
        let dir = dir.strip_prefix(r"\\?\").unwrap_or(dir);
        if matches!(dir.as_bytes(), [drive, b':', b'\\', _, ..] if drive.is_ascii_alphabetic())
            && !dir.contains(['\n', '\r', '"', '/'])
        {
            return vec!["/S".into(), wait, "/RELAUNCH".into(), format!("/D={dir}")];
        }
    }
    vec![wait]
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

    let dir = env
        .install_dir
        .as_deref()
        .filter(|_| env.install_format == InstallFormat::WindowsNsis);
    let args = build_nsis_args(std::process::id(), dir);
    let mut cmd = Command::new(&canonical);
    for arg in &args {
        // NSIS consumes the entire *unquoted* remainder of the command line after /D=.
        #[cfg(windows)]
        if arg.starts_with("/D=") {
            use std::os::windows::process::CommandExt;
            cmd.raw_arg(arg);
            continue;
        }
        cmd.arg(arg);
    }

    cmd.spawn().map_err(|err| {
        UpdateError::InstallFailed(format!(
            "Não foi possível iniciar o instalador NSIS do ControLAB: {err}"
        ))
    })?;

    Ok(InstallOutcome::ExitForExternalUpdate {
        message:
            "Instalador NSIS iniciado. O ControLAB será encerrado para concluir a atualização."
                .into(),
    })
}
