//! Platform, architecture and installation-format detection.
//!
//! On Linux, installation format is determined from the actual running binary
//! (AppImage environment, RPM/DEB package ownership of the executable) rather
//! than guessing solely from `/etc/os-release`.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Linux,
    Windows,
    Android,
    MacOs,
    Other,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "android") {
            Self::Android
        } else if cfg!(target_os = "linux") {
            Self::Linux
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else if cfg!(target_os = "macos") {
            Self::MacOs
        } else {
            Self::Other
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::Linux => "Linux",
            Self::Windows => "Windows",
            Self::Android => "Android",
            Self::MacOs => "macOS",
            Self::Other => "Outro",
        }
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.display_name())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Arch {
    #[serde(rename = "x86_64")]
    X86_64,
    #[serde(rename = "aarch64")]
    Aarch64,
    Other,
}

impl Arch {
    pub fn current() -> Self {
        match std::env::consts::ARCH {
            "x86_64" => Self::X86_64,
            "aarch64" => Self::Aarch64,
            _ => Self::Other,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::X86_64 => "x86_64",
            Self::Aarch64 => "aarch64",
            Self::Other => "other",
        }
    }

    pub fn android_abi(self) -> &'static str {
        match self {
            Self::Aarch64 => "arm64-v8a",
            Self::X86_64 => "x86_64",
            Self::Other => "unknown",
        }
    }

    pub fn from_android_abi(abi: &str) -> Self {
        match abi.trim() {
            "arm64-v8a" | "aarch64" => Self::Aarch64,
            "x86_64" => Self::X86_64,
            _ => Self::Other,
        }
    }
}

impl fmt::Display for Arch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Detected packaging/installation format of the running ControLAB instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallFormat {
    LinuxDeb,
    LinuxRpm,
    LinuxAppImage,
    LinuxPortable,
    WindowsNsis,
    WindowsPortable,
    AndroidApk,
    Unknown,
}

impl InstallFormat {
    pub fn display_pt_br(self) -> &'static str {
        match self {
            Self::LinuxDeb => "Pacote DEB (sistema)",
            Self::LinuxRpm => "Pacote RPM (sistema)",
            Self::LinuxAppImage => "AppImage (portátil)",
            Self::LinuxPortable => "Instalação portátil / desenvolvimento",
            Self::WindowsNsis => "Instalador NSIS (Windows)",
            Self::WindowsPortable => "Executável portátil (Windows)",
            Self::AndroidApk => "Aplicativo Android (APK)",
            Self::Unknown => "Desconhecido",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::LinuxDeb => "DEB",
            Self::LinuxRpm => "RPM",
            Self::LinuxAppImage => "AppImage",
            Self::LinuxPortable => "Portátil",
            Self::WindowsNsis => "NSIS",
            Self::WindowsPortable => "Portátil",
            Self::AndroidApk => "APK",
            Self::Unknown => "Desconhecido",
        }
    }
}

/// Artifact format listed in manifests / GitHub releases.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ArtifactFormat {
    Deb,
    Rpm,
    AppImage,
    Nsis,
    Apk,
}

impl ArtifactFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Deb => "deb",
            Self::Rpm => "rpm",
            Self::AppImage => "appimage",
            Self::Nsis => "nsis",
            Self::Apk => "apk",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Deb => "DEB",
            Self::Rpm => "RPM",
            Self::AppImage => "AppImage",
            Self::Nsis => "NSIS (.exe)",
            Self::Apk => "APK",
        }
    }
}

impl fmt::Display for ArtifactFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Complete runtime environment snapshot used for update selection and installation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvironmentInfo {
    pub platform: Platform,
    pub arch: Arch,
    pub install_format: InstallFormat,
    pub current_exe: Option<PathBuf>,
    pub appimage_path: Option<PathBuf>,
    pub install_dir: Option<PathBuf>,
    pub os_detail: String,
    pub android_abis: Vec<String>,
    pub android_sdk_int: Option<u32>,
    pub android_version_code: Option<u64>,
    pub android_signing_cert_sha256: Option<String>,
}

impl EnvironmentInfo {
    pub fn summary_badge(&self) -> String {
        let arch = if self.platform == Platform::Android {
            self.android_abis
                .first()
                .map(String::as_str)
                .unwrap_or_else(|| self.arch.android_abi())
        } else {
            self.arch.as_str()
        };
        format!(
            "{} • {} • {}",
            self.platform.display_name(),
            arch,
            self.install_format.short_label()
        )
    }
}

/// Pure inputs for deterministic environment detection (enables exhaustive unit testing).
#[derive(Debug, Clone, Default)]
pub struct DetectionProbe {
    pub platform: Option<Platform>,
    pub arch: Option<Arch>,
    pub current_exe: Option<PathBuf>,
    pub appimage_env: Option<PathBuf>,
    pub appimage_exists: bool,
    pub rpm_owns_exe: bool,
    pub dpkg_owns_exe: bool,
    pub windows_uninstaller_present: bool,
    pub os_detail: Option<String>,
    pub android_abis: Vec<String>,
    pub android_sdk_int: Option<u32>,
    pub android_version_code: Option<u64>,
    pub android_signing_cert_sha256: Option<String>,
}

/// Deterministic detection logic independent of live OS calls.
pub fn detect_from_probe(probe: DetectionProbe) -> EnvironmentInfo {
    let platform = probe.platform.unwrap_or_else(Platform::current);
    let arch = probe.arch.unwrap_or_else(Arch::current);
    let install_dir = probe
        .current_exe
        .as_deref()
        .and_then(Path::parent)
        .map(Path::to_path_buf);

    let (install_format, appimage_path) = match platform {
        Platform::Android => (InstallFormat::AndroidApk, None),
        Platform::Windows => {
            let fmt = if probe.windows_uninstaller_present {
                InstallFormat::WindowsNsis
            } else {
                InstallFormat::WindowsPortable
            };
            (fmt, None)
        }
        Platform::Linux => {
            // Priority 1: APPIMAGE environment variable ALWAYS takes precedence over distro.
            if let Some(appimage) = probe.appimage_env.filter(|_| probe.appimage_exists) {
                (InstallFormat::LinuxAppImage, Some(appimage))
            } else if probe.rpm_owns_exe {
                // Priority 2: Running executable owned by RPM database.
                (InstallFormat::LinuxRpm, None)
            } else if probe.dpkg_owns_exe {
                // Priority 3: Running executable owned by DPKG database.
                (InstallFormat::LinuxDeb, None)
            } else {
                // Priority 4: Portable or development binary (never blindly assume DEB/RPM!).
                (InstallFormat::LinuxPortable, None)
            }
        }
        Platform::MacOs | Platform::Other => (InstallFormat::Unknown, None),
    };

    let os_detail = probe
        .os_detail
        .unwrap_or_else(|| platform.display_name().to_owned());

    let android_abis = if platform == Platform::Android && probe.android_abis.is_empty() {
        vec![arch.android_abi().to_owned()]
    } else {
        probe.android_abis
    };

    EnvironmentInfo {
        platform,
        arch,
        install_format,
        current_exe: probe.current_exe,
        appimage_path,
        install_dir,
        os_detail,
        android_abis,
        android_sdk_int: probe.android_sdk_int,
        android_version_code: probe.android_version_code,
        android_signing_cert_sha256: probe.android_signing_cert_sha256,
    }
}

/// Detects the current runtime environment from the host operating system.
pub fn detect_environment() -> EnvironmentInfo {
    let platform = Platform::current();
    let arch = Arch::current();
    let current_exe = std::env::current_exe()
        .ok()
        .map(|p| std::fs::canonicalize(&p).unwrap_or(p));

    let mut probe = DetectionProbe {
        platform: Some(platform),
        arch: Some(arch),
        current_exe: current_exe.clone(),
        ..Default::default()
    };

    match platform {
        Platform::Linux => {
            if let Some(raw) = std::env::var_os("APPIMAGE").filter(|v| !v.is_empty()) {
                let path = PathBuf::from(raw);
                let resolved = std::fs::canonicalize(&path).unwrap_or(path);
                probe.appimage_exists = resolved.is_file();
                probe.appimage_env = Some(resolved);
            }
            if !probe.appimage_exists
                && let Some(exe) = current_exe.as_deref()
            {
                probe.rpm_owns_exe = check_rpm_owns(exe);
                if !probe.rpm_owns_exe {
                    probe.dpkg_owns_exe = check_dpkg_owns(exe);
                }
            }
            probe.os_detail = read_linux_os_pretty_name().or_else(|| Some("Linux".into()));
        }
        Platform::Windows => {
            probe.windows_uninstaller_present = current_exe
                .as_deref()
                .and_then(Path::parent)
                .is_some_and(|dir| {
                    dir.join("uninstall.exe").is_file()
                        && dir.join("bundle.json").is_file()
                        && dir.join("engine").is_dir()
                });
            probe.os_detail = Some("Windows".into());
        }
        Platform::Android => {
            probe.os_detail = Some("Android".into());
            probe.android_abis = vec![arch.android_abi().to_owned()];
        }
        _ => {
            probe.os_detail = Some(platform.display_name().to_owned());
        }
    }

    detect_from_probe(probe)
}

fn check_rpm_owns(exe: &Path) -> bool {
    Command::new("rpm")
        .args(["-qf", "--queryformat", "%{NAME}"])
        .arg(exe)
        .output()
        .is_ok_and(|out| {
            out.status.success()
                && String::from_utf8_lossy(&out.stdout)
                    .trim()
                    .eq_ignore_ascii_case("controlab")
        })
}

fn check_dpkg_owns(exe: &Path) -> bool {
    Command::new("dpkg-query")
        .arg("-S")
        .arg(exe)
        .output()
        .is_ok_and(|out| {
            out.status.success()
                && String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .any(|line| line.starts_with("controlab:") || line.starts_with("controlab "))
        })
}

fn read_linux_os_pretty_name() -> Option<String> {
    let text = std::fs::read_to_string("/etc/os-release").ok()?;
    for line in text.lines() {
        if let Some(val) = line.strip_prefix("PRETTY_NAME=") {
            return Some(val.trim_matches('"').trim_matches('\'').to_owned());
        }
    }
    None
}
