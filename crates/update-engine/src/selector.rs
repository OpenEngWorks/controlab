//! Deterministic installer selection matching runtime `(Platform, Arch, InstallFormat)`
//! against manifest artifacts or GitHub Releases asset lists.

use crate::manifest::ManifestArtifact;
use crate::platform::{Arch, ArtifactFormat, EnvironmentInfo, InstallFormat, Platform};
use crate::security::is_valid_sha256_hex;
use std::collections::BTreeMap;

/// Normalized candidate asset from a GitHub Release when no `updates.json` manifest exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseAssetInfo {
    pub name: String,
    pub download_url: String,
    pub size: u64,
    pub sha256: Option<String>,
}

/// Selected installer ready for download and verification.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SelectedArtifact {
    pub platform: Platform,
    pub arch: Arch,
    pub format: ArtifactFormat,
    pub filename: String,
    pub url: String,
    pub size: u64,
    pub sha256: Option<String>,
    pub android_version_code: Option<u32>,
    pub android_cert_sha256: Option<String>,
    pub android_application_id: Option<String>,
    pub authenticode_signed: bool,
    pub from_manifest: bool,
}

/// Selects the exact matching artifact from a validated `updates.json` manifest.
pub fn select_from_manifest(
    env: &EnvironmentInfo,
    artifacts: &[ManifestArtifact],
) -> Option<SelectedArtifact> {
    let desired_format = desired_artifact_format(env)?;
    let chosen = artifacts.iter().find(|a| {
        a.platform == env.platform
            && a.format == desired_format
            && arch_compatible(env, a.arch, &a.min_system.android_abis)
    })?;
    Some(SelectedArtifact {
        platform: chosen.platform,
        arch: chosen.arch,
        format: chosen.format,
        filename: chosen.filename.clone(),
        url: chosen.url.clone(),
        size: chosen.size,
        sha256: Some(chosen.sha256.to_ascii_lowercase()),
        android_version_code: chosen.min_system.android_version_code,
        android_cert_sha256: chosen.signature.android_cert_sha256.clone(),
        android_application_id: chosen.min_system.android_application_id.clone(),
        authenticode_signed: chosen.signature.authenticode_signed,
        from_manifest: true,
    })
}

/// Selects a compatible artifact from legacy GitHub Releases asset lists + optional `SHA256SUMS.txt`.
pub fn select_from_github_assets(
    env: &EnvironmentInfo,
    assets: &[ReleaseAssetInfo],
    checksums: &BTreeMap<String, String>,
) -> Option<SelectedArtifact> {
    let desired_format = desired_artifact_format(env)?;
    let chosen = assets
        .iter()
        .filter_map(|asset| {
            let (platform, arch, format) = classify_filename(&asset.name)?;
            if platform == env.platform
                && format == desired_format
                && legacy_arch_compatible(env, arch, &asset.name)
            {
                Some((asset, platform, arch, format))
            } else {
                None
            }
        })
        // Prefer exact arch-tagged filenames over generic ones (e.g. android-x86_64.apk over android.apk)
        .max_by_key(|(asset, _, _, _)| specificity_score(&asset.name, env))?;

    let (asset, platform, arch, format) = chosen;
    let sha256 = checksums
        .get(&asset.name)
        .cloned()
        .or_else(|| asset.sha256.clone())
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| is_valid_sha256_hex(s));

    Some(SelectedArtifact {
        platform,
        arch,
        format,
        filename: asset.name.clone(),
        url: asset.download_url.clone(),
        size: asset.size,
        sha256,
        android_version_code: None,
        android_cert_sha256: None,
        android_application_id: None,
        authenticode_signed: false,
        from_manifest: false,
    })
}

/// Maps runtime `InstallFormat` to the exact required `ArtifactFormat`.
pub fn desired_artifact_format(env: &EnvironmentInfo) -> Option<ArtifactFormat> {
    match (env.platform, env.install_format) {
        (Platform::Linux, InstallFormat::LinuxDeb) => Some(ArtifactFormat::Deb),
        (Platform::Linux, InstallFormat::LinuxRpm) => Some(ArtifactFormat::Rpm),
        (Platform::Linux, InstallFormat::LinuxAppImage) => Some(ArtifactFormat::AppImage),
        // Portable/dev Linux builds prefer AppImage as the portable package format.
        (Platform::Linux, InstallFormat::LinuxPortable) => Some(ArtifactFormat::AppImage),
        (Platform::Windows, InstallFormat::WindowsNsis | InstallFormat::WindowsPortable) => {
            Some(ArtifactFormat::Nsis)
        }
        (Platform::Android, InstallFormat::AndroidApk) => Some(ArtifactFormat::Apk),
        _ => None,
    }
}

fn arch_compatible(env: &EnvironmentInfo, artifact_arch: Arch, android_abis: &[String]) -> bool {
    if env.platform == Platform::Android && !android_abis.is_empty() {
        let device_abis: Vec<&str> = if env.android_abis.is_empty() {
            vec![env.arch.android_abi()]
        } else {
            env.android_abis.iter().map(String::as_str).collect()
        };
        return device_abis
            .iter()
            .any(|d| android_abis.iter().any(|a| a == d));
    }
    artifact_arch == env.arch && env.arch != Arch::Other
}

fn legacy_arch_compatible(env: &EnvironmentInfo, artifact_arch: Arch, filename: &str) -> bool {
    if env.platform == Platform::Android {
        let lower = filename.to_ascii_lowercase();
        if lower.contains("arm64") || lower.contains("aarch64") {
            return env.arch == Arch::Aarch64 || env.android_abis.iter().any(|a| a == "arm64-v8a");
        }
        if lower.contains("x86_64") || lower.contains("x64") {
            return env.arch == Arch::X86_64 || env.android_abis.iter().any(|a| a == "x86_64");
        }
        // Historical `ControLAB-vX.Y.Z-android.apk` was built strictly for `arm64-v8a`.
        return env.arch == Arch::Aarch64 || env.android_abis.iter().any(|a| a == "arm64-v8a");
    }
    artifact_arch == env.arch && env.arch != Arch::Other
}

fn specificity_score(filename: &str, env: &EnvironmentInfo) -> u8 {
    let lower = filename.to_ascii_lowercase();
    if env.platform == Platform::Android {
        let abi = env.arch.android_abi();
        if lower.contains(abi) {
            return 2;
        }
    }
    1
}

/// Infers `(Platform, Arch, ArtifactFormat)` from official ControLAB installer naming conventions.
pub fn classify_filename(filename: &str) -> Option<(Platform, Arch, ArtifactFormat)> {
    let lower = filename.to_ascii_lowercase();
    if lower.ends_with(".deb") {
        let arch = if lower.contains("amd64") || lower.contains("x86_64") {
            Arch::X86_64
        } else if lower.contains("arm64") || lower.contains("aarch64") {
            Arch::Aarch64
        } else {
            Arch::Other
        };
        return Some((Platform::Linux, arch, ArtifactFormat::Deb));
    }
    if lower.ends_with(".rpm") {
        let arch = if lower.contains("x86_64") || lower.contains("amd64") {
            Arch::X86_64
        } else if lower.contains("aarch64") || lower.contains("arm64") {
            Arch::Aarch64
        } else {
            Arch::Other
        };
        return Some((Platform::Linux, arch, ArtifactFormat::Rpm));
    }
    if lower.ends_with(".appimage") {
        let arch = if lower.contains("x86_64") || lower.contains("amd64") {
            Arch::X86_64
        } else if lower.contains("aarch64") || lower.contains("arm64") {
            Arch::Aarch64
        } else {
            Arch::Other
        };
        return Some((Platform::Linux, arch, ArtifactFormat::AppImage));
    }
    if lower.ends_with(".exe") {
        let arch = if lower.contains("x64") || lower.contains("x86_64") || lower.contains("amd64") {
            Arch::X86_64
        } else if lower.contains("arm64") || lower.contains("aarch64") {
            Arch::Aarch64
        } else {
            Arch::Other
        };
        return Some((Platform::Windows, arch, ArtifactFormat::Nsis));
    }
    if lower.ends_with(".apk") {
        let arch = if lower.contains("x86_64") || lower.contains("x64") {
            Arch::X86_64
        } else {
            // Standard ControLAB Android APKs target arm64-v8a unless tagged x86_64.
            Arch::Aarch64
        };
        return Some((Platform::Android, arch, ArtifactFormat::Apk));
    }
    None
}
