//! Linux native updater supporting DEB, RPM and AppImage.
//!
//! Security guarantees:
//! - GUI never runs as root and never prompts for passwords in custom forms.
//! - System package upgrades invoke `pkexec` with explicit `argv` (never `sh -c`).
//! - AppImage replacement uses a native Rust helper mode (`--apply-appimage-update`)
//!   with backup preservation, post-copy SHA-256 verification and automatic rollback on error.

use crate::installer::InstallOutcome;
use crate::platform::{EnvironmentInfo, InstallFormat};
use crate::security::verify_file_integrity;
use crate::state::UpdateError;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(unix)]
fn set_executable(path: &Path) -> Result<(), UpdateError> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o755))
        .map_err(|err| UpdateError::Io(format!("Não foi possível ajustar permissão +x: {err}")))
}

#[cfg(not(unix))]
fn set_executable(_path: &Path) -> Result<(), UpdateError> {
    Ok(())
}

/// Checks if an executable exists in `PATH`.
pub fn command_exists(program: &str) -> bool {
    let p = Path::new(program);
    if p.components().count() > 1 {
        return p.is_file();
    }
    std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .any(|dir| dir.join(program).is_file())
}

/// Dispatches Linux installation according to the detected `InstallFormat`.
pub fn install_linux(
    env: &EnvironmentInfo,
    verified_file: &Path,
    expected_sha256: &str,
) -> Result<InstallOutcome, UpdateError> {
    let canonical_pkg = fs::canonicalize(verified_file)
        .map_err(|err| UpdateError::Io(format!("Instalador não encontrado: {err}")))?;

    match env.install_format {
        InstallFormat::LinuxAppImage => install_appimage(env, &canonical_pkg, expected_sha256),
        InstallFormat::LinuxDeb => install_deb(&canonical_pkg),
        InstallFormat::LinuxRpm => install_rpm(&canonical_pkg),
        InstallFormat::LinuxPortable => {
            set_executable(&canonical_pkg)?;
            Ok(InstallOutcome::ManualFallback {
                verified_path: canonical_pkg.clone(),
                instructions: format!(
                    "O ControLAB está em execução portátil/desenvolvimento. A nova AppImage foi baixada e verificada em:\n{}\nVocê pode executá-la diretamente ou substituí-la no local desejado.",
                    canonical_pkg.display()
                ),
            })
        }
        _ => Ok(InstallOutcome::ManualFallback {
            verified_path: canonical_pkg.clone(),
            instructions: format!(
                "Formato de instalação Linux não reconhecido. Instalador verificado salvo em:\n{}",
                canonical_pkg.display()
            ),
        }),
    }
}

fn install_deb(deb_path: &Path) -> Result<InstallOutcome, UpdateError> {
    let manual_cmd = format!("sudo apt install \"{}\"", deb_path.display());
    if !command_exists("pkexec") || !has_graphical_session() {
        return Ok(InstallOutcome::ManualFallback {
            verified_path: deb_path.to_path_buf(),
            instructions: format!(
                "Autorização gráfica (pkexec/Polkit) indisponível neste ambiente. Instale o pacote verificado manualmente:\n{manual_cmd}"
            ),
        });
    }

    let mut cmd = Command::new("pkexec");
    if command_exists("apt-get") {
        cmd.args(["apt-get", "install", "-y", "--"]).arg(deb_path);
    } else if command_exists("dpkg") {
        cmd.args(["dpkg", "-i", "--"]).arg(deb_path);
    } else {
        return Ok(InstallOutcome::ManualFallback {
            verified_path: deb_path.to_path_buf(),
            instructions: format!(
                "Nenhum gerenciador DEB (apt-get/dpkg) encontrado. Pacote verificado em:\n{}",
                deb_path.display()
            ),
        });
    }

    run_pkexec_command(cmd, deb_path, &manual_cmd, "DEB")
}

fn install_rpm(rpm_path: &Path) -> Result<InstallOutcome, UpdateError> {
    let manual_cmd = format!("sudo dnf install \"{}\"", rpm_path.display());
    if !command_exists("pkexec") || !has_graphical_session() {
        return Ok(InstallOutcome::ManualFallback {
            verified_path: rpm_path.to_path_buf(),
            instructions: format!(
                "Autorização gráfica (pkexec/Polkit) indisponível neste ambiente. Instale o pacote verificado manualmente:\n{manual_cmd}"
            ),
        });
    }

    let mut cmd = Command::new("pkexec");
    if command_exists("dnf") {
        cmd.args(["dnf", "install", "-y", "--"]).arg(rpm_path);
    } else if command_exists("zypper") {
        cmd.args(["zypper", "--non-interactive", "install", "--"])
            .arg(rpm_path);
    } else if command_exists("rpm") {
        cmd.args(["rpm", "-Uvh", "--"]).arg(rpm_path);
    } else {
        return Ok(InstallOutcome::ManualFallback {
            verified_path: rpm_path.to_path_buf(),
            instructions: format!(
                "Nenhum gerenciador RPM (dnf/zypper/rpm) encontrado. Pacote verificado em:\n{}",
                rpm_path.display()
            ),
        });
    }

    run_pkexec_command(cmd, rpm_path, &manual_cmd, "RPM")
}

fn run_pkexec_command(
    mut cmd: Command,
    pkg_path: &Path,
    manual_cmd: &str,
    format_name: &str,
) -> Result<InstallOutcome, UpdateError> {
    let output = cmd.output().map_err(|err| {
        UpdateError::InstallFailed(format!("Não foi possível iniciar pkexec: {err}"))
    })?;

    if output.status.success() {
        return Ok(InstallOutcome::Completed {
            restart_required: true,
            message: format!(
                "Pacote {format_name} instalado com sucesso. Suas preferências e scripts foram preservados. Reinicie o ControLAB para usar a nova versão."
            ),
        });
    }

    let code = output.status.code().unwrap_or(-1);
    if code == 126 || code == 127 {
        return Err(UpdateError::Cancelled);
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if stderr.to_ascii_lowercase().contains("authentication agent")
        || stderr.to_ascii_lowercase().contains("no polkit")
    {
        return Ok(InstallOutcome::ManualFallback {
            verified_path: pkg_path.to_path_buf(),
            instructions: format!(
                "Agente de autenticação Polkit indisponível neste ambiente. Execute manualmente:\n{manual_cmd}"
            ),
        });
    }
    Err(UpdateError::InstallFailed(format!(
        "Gerenciador de pacotes {format_name} retornou código {code}{}{}",
        if stderr.is_empty() { "" } else { ": " },
        stderr
    )))
}

fn has_graphical_session() -> bool {
    std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some()
}

fn install_appimage(
    env: &EnvironmentInfo,
    new_appimage: &Path,
    expected_sha256: &str,
) -> Result<InstallOutcome, UpdateError> {
    let Some(target_appimage) = env.appimage_path.as_deref() else {
        return Ok(InstallOutcome::ManualFallback {
            verified_path: new_appimage.to_path_buf(),
            instructions: format!(
                "Caminho real da AppImage atual não foi identificado. Nova AppImage verificada em:\n{}",
                new_appimage.display()
            ),
        });
    };

    let target_parent = target_appimage
        .parent()
        .ok_or_else(|| UpdateError::InstallFailed("Diretório da AppImage inválido.".into()))?;
    if !is_dir_writable(target_parent) {
        set_executable(new_appimage)?;
        return Ok(InstallOutcome::ManualFallback {
            verified_path: new_appimage.to_path_buf(),
            instructions: format!(
                "Sem permissão de escrita na pasta da AppImage atual ({}). A nova AppImage verificada está pronta em:\n{}",
                target_parent.display(),
                new_appimage.display()
            ),
        });
    }

    set_executable(new_appimage)?;

    // Invoke the newly verified AppImage itself as the native Rust swap helper!
    // Its `AppRun` forwards `"$@"` directly to `controlab`, which handles
    // `--apply-appimage-update` before initializing any GUI/OpenGL context.
    let pid = std::process::id().to_string();
    let mut cmd = Command::new(new_appimage);
    cmd.args(["--apply-appimage-update", "--pid", &pid, "--target"])
        .arg(target_appimage)
        .arg("--new")
        .arg(new_appimage)
        .arg("--sha256")
        .arg(expected_sha256)
        .arg("--relaunch")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    cmd.spawn().map_err(|err| {
        UpdateError::InstallFailed(format!(
            "Não foi possível iniciar o auxiliar nativo de substituição da AppImage: {err}"
        ))
    })?;

    Ok(InstallOutcome::ExitForExternalUpdate {
        message: "Encerrando a versão atual para concluir a substituição segura da AppImage e reiniciar o ControLAB...".into(),
    })
}

fn is_dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".controlab-write-probe-{}", std::process::id()));
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Parameters for the native Rust AppImage swap helper (`controlab --apply-appimage-update ...`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppImageSwapRequest {
    pub old_pid: Option<u32>,
    pub target_path: PathBuf,
    pub new_path: PathBuf,
    pub expected_sha256: String,
    pub relaunch: bool,
    pub wait_timeout: Duration,
}

/// Parses CLI arguments for `--apply-appimage-update`.
pub fn parse_appimage_swap_args(args: &[String]) -> Result<Option<AppImageSwapRequest>, String> {
    if !args.iter().any(|a| a == "--apply-appimage-update") {
        return Ok(None);
    }
    let mut old_pid = None;
    let mut target_path = None;
    let mut new_path = None;
    let mut expected_sha256 = None;
    let mut relaunch = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--pid" => {
                i += 1;
                let val = args.get(i).ok_or("Valor ausente para --pid")?;
                old_pid = Some(
                    val.parse::<u32>()
                        .map_err(|_| format!("PID inválido: {val}"))?,
                );
            }
            "--target" => {
                i += 1;
                target_path = Some(PathBuf::from(
                    args.get(i).ok_or("Valor ausente para --target")?,
                ));
            }
            "--new" => {
                i += 1;
                new_path = Some(PathBuf::from(
                    args.get(i).ok_or("Valor ausente para --new")?,
                ));
            }
            "--sha256" => {
                i += 1;
                expected_sha256 =
                    Some(args.get(i).ok_or("Valor ausente para --sha256")?.to_owned());
            }
            "--relaunch" => {
                relaunch = true;
            }
            _ => {}
        }
        i += 1;
    }

    Ok(Some(AppImageSwapRequest {
        old_pid,
        target_path: target_path.ok_or("Argumento --target obrigatório")?,
        new_path: new_path.ok_or("Argumento --new obrigatório")?,
        expected_sha256: expected_sha256.ok_or("Argumento --sha256 obrigatório")?,
        relaunch,
        wait_timeout: Duration::from_secs(15),
    }))
}

/// Safely replaces `req.target_path` with `req.new_path` preserving a backup and rolling back
/// automatically on any verification, copy, permission or relaunch error.
pub fn execute_appimage_swap(req: &AppImageSwapRequest) -> Result<(), String> {
    if let Some(pid) = req.old_pid {
        wait_for_pid_exit(pid, req.wait_timeout)?;
    }

    // 1. Verify integrity of the new AppImage before touching the existing one.
    verify_file_integrity(&req.new_path, &req.expected_sha256, None)
        .map_err(|err| format!("Nova AppImage falhou na verificação pré-substituição: {err}"))?;

    let parent = req
        .target_path
        .parent()
        .ok_or("Diretório da AppImage de destino inválido.")?;
    let file_name = req
        .target_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("Nome da AppImage de destino inválido.")?;

    let staging_path = parent.join(format!(".{file_name}.staging.{}", std::process::id()));
    let backup_path = parent.join(format!(".{file_name}.bak.{}", std::process::id()));

    // 2. Copy new AppImage into staging on the same filesystem as target_path and mark +x.
    fs::copy(&req.new_path, &staging_path)
        .map_err(|err| format!("Falha ao copiar nova AppImage para staging: {err}"))?;
    if let Err(err) = set_executable(&staging_path) {
        let _ = fs::remove_file(&staging_path);
        return Err(err.to_string());
    }

    // 3. Re-verify SHA-256 of the staged file on the destination filesystem.
    if let Err(err) = verify_file_integrity(&staging_path, &req.expected_sha256, None) {
        let _ = fs::remove_file(&staging_path);
        return Err(format!("Verificação pós-cópia da AppImage falhou: {err}"));
    }

    // 4. Move current AppImage to backup (if it exists).
    let had_backup = if req.target_path.exists() {
        fs::rename(&req.target_path, &backup_path).map_err(|err| {
            let _ = fs::remove_file(&staging_path);
            format!("Falha ao preservar backup da AppImage anterior: {err}")
        })?;
        true
    } else {
        false
    };

    // 5. Atomically promote staging -> target. Roll back on failure.
    if let Err(err) = fs::rename(&staging_path, &req.target_path) {
        let _ = fs::remove_file(&staging_path);
        if had_backup {
            let _ = fs::rename(&backup_path, &req.target_path);
        }
        return Err(format!(
            "Falha ao promover nova AppImage (versão anterior restaurada): {err}"
        ));
    }

    // 6. Optional relaunch; if launching the updated AppImage fails, restore backup automatically!
    if req.relaunch
        && let Err(err) = Command::new(&req.target_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    {
        if had_backup {
            let _ = fs::remove_file(&req.target_path);
            let _ = fs::rename(&backup_path, &req.target_path);
        }
        return Err(format!(
            "Falha ao reiniciar a AppImage atualizada (versão anterior restaurada): {err}"
        ));
    }

    // 7. Cleanup temporary backup only after successful replacement + spawn.
    if had_backup {
        let _ = fs::remove_file(&backup_path);
    }
    Ok(())
}

fn wait_for_pid_exit(pid: u32, timeout: Duration) -> Result<(), String> {
    let proc_dir = PathBuf::from(format!("/proc/{pid}"));
    let start = Instant::now();
    while proc_dir.exists() {
        if start.elapsed() >= timeout {
            return Err(
                "O ControLAB ainda está aberto. A AppImage original foi preservada.".into(),
            );
        }
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}
