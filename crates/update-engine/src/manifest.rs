//! Versioned update manifest (`updates.json`), detached Ed25519 signature envelope
//! (`updates.json.sig`) and `SHA256SUMS.txt` parsing/generation.

use crate::platform::{Arch, ArtifactFormat, Platform};
use crate::security::{UrlPolicy, is_valid_sha256_hex, validate_download_url, validate_filename};
use crate::version::{Channel, parse_semver};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MANIFEST_SCHEMA_VERSION: u32 = 1;
pub const MANIFEST_FILENAME: &str = "updates.json";
pub const MANIFEST_SIGNATURE_FILENAME: &str = "updates.json.sig";
pub const CHECKSUMS_FILENAME: &str = "SHA256SUMS.txt";

/// Versioned update manifest published alongside release artifacts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateManifest {
    pub schema_version: u32,
    pub app: String,
    pub version: String,
    pub tag: String,
    pub commit: String,
    pub channel: Channel,
    pub published_at: String,
    #[serde(default)]
    pub release_notes: String,
    #[serde(default)]
    pub key_id: String,
    pub artifacts: Vec<ManifestArtifact>,
}

/// Single downloadable installer artifact entry in `updates.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestArtifact {
    pub platform: Platform,
    pub arch: Arch,
    pub format: ArtifactFormat,
    pub filename: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
    #[serde(default)]
    pub min_system: MinSystemRequirements,
    #[serde(default)]
    pub signature: ArtifactSignatureInfo,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MinSystemRequirements {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub glibc: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub windows_min: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub android_min_sdk: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub android_application_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub android_version_code: Option<u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub android_abis: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactSignatureInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub android_cert_sha256: Option<String>,
    #[serde(default)]
    pub authenticode_signed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authenticode_subject: Option<String>,
}

/// Detached cryptographic signature envelope stored in `updates.json.sig`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestSignature {
    pub schema_version: u32,
    pub algorithm: String,
    pub key_id: String,
    pub manifest_sha256: String,
    pub signature_b64: String,
}

impl UpdateManifest {
    /// Validates structural invariants, SemVer, filenames, hashes and URL allowlist.
    pub fn validate(&self, url_policy: &UrlPolicy) -> Result<semver::Version, String> {
        if self.schema_version != MANIFEST_SCHEMA_VERSION {
            return Err(format!(
                "Versão de esquema do manifesto não suportada: {} (esperado {MANIFEST_SCHEMA_VERSION}).",
                self.schema_version
            ));
        }
        if self.app.trim() != "ControLAB" {
            return Err(format!(
                "Manifesto pertence a outro aplicativo: '{}'.",
                self.app
            ));
        }
        let version = parse_semver(&self.version)?;
        if self.tag.trim().is_empty() {
            return Err("Manifesto sem tag de origem.".into());
        }
        let tag_version = parse_semver(&self.tag)?;
        if tag_version != version {
            return Err(format!(
                "Versão do manifesto ({version}) diverge da tag ({}).",
                self.tag
            ));
        }
        if self.artifacts.is_empty() {
            return Err("Manifesto não lista nenhum instalador.".into());
        }
        for artifact in &self.artifacts {
            validate_filename(&artifact.filename)?;
            validate_download_url(&artifact.url, url_policy)?;
            if artifact.size == 0 {
                return Err(format!(
                    "Artefato '{}' possui tamanho inválido (0 bytes).",
                    artifact.filename
                ));
            }
            if !is_valid_sha256_hex(&artifact.sha256) {
                return Err(format!(
                    "Artefato '{}' possui digest SHA-256 inválido.",
                    artifact.filename
                ));
            }
        }
        Ok(version)
    }
}

/// Parses a standard `SHA256SUMS.txt` file (`<64-hex>  <filename>`).
pub fn parse_sha256sums(text: &str) -> Result<BTreeMap<String, String>, String> {
    let mut map = BTreeMap::new();
    for (idx, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(name_raw) = parts.next() else {
            return Err(format!(
                "Linha {} de SHA256SUMS.txt inválida: nome ausente.",
                idx + 1
            ));
        };
        let hash_lower = hash.to_ascii_lowercase();
        if !is_valid_sha256_hex(&hash_lower) {
            return Err(format!(
                "Linha {} de SHA256SUMS.txt contém hash SHA-256 inválido.",
                idx + 1
            ));
        }
        let name = name_raw.trim_start_matches('*');
        validate_filename(name)?;
        map.insert(name.to_owned(), hash_lower);
    }
    Ok(map)
}

/// Formats a deterministic `SHA256SUMS.txt` sorted by filename.
pub fn format_sha256sums(entries: &BTreeMap<String, String>) -> String {
    let mut out = String::new();
    for (name, digest) in entries {
        out.push_str(&digest.to_ascii_lowercase());
        out.push_str("  ");
        out.push_str(name);
        out.push('\n');
    }
    out
}
