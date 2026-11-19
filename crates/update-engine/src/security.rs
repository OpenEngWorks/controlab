//! Integrity (SHA-256), cryptographic authenticity (Ed25519), URL allowlisting and
//! authenticity/legacy-compatibility policy for ControLAB updates.

use crate::manifest::ManifestSignature;
use base64::Engine;
use ring::rand::SystemRandom;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

/// Official GitHub hosts authorized to serve release metadata and installer downloads.
pub const OFFICIAL_GITHUB_HOSTS: &[&str] = &[
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
    "codeload.github.com",
];

/// Trusted public verification key embedded in the application (no private key is ever embedded).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedPublicKey {
    pub key_id: String,
    pub public_key_b64: String,
}

/// Generated Ed25519 keypair returned by `generate_ed25519_keypair` (used only by `xtask` / tests).
#[derive(Debug, Clone)]
pub struct GeneratedKeypair {
    pub key_id: String,
    pub public_key_b64: String,
    pub private_pkcs8_b64: String,
}

/// URL validation policy controlling allowed schemes and hosts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlPolicy {
    pub require_https: bool,
    pub allowed_hosts: Vec<String>,
}

impl Default for UrlPolicy {
    fn default() -> Self {
        Self::production()
    }
}

impl UrlPolicy {
    /// Strict production policy: HTTPS-only, official GitHub release domains only.
    pub fn production() -> Self {
        Self {
            require_https: true,
            allowed_hosts: OFFICIAL_GITHUB_HOSTS
                .iter()
                .map(|h| (*h).to_owned())
                .collect(),
        }
    }

    /// Isolated test policy permitting loopback / Android emulator host loopback (`10.0.2.2`).
    pub fn isolated_test(extra_hosts: &[&str]) -> Self {
        let mut allowed_hosts: Vec<String> = OFFICIAL_GITHUB_HOSTS
            .iter()
            .map(|h| (*h).to_owned())
            .collect();
        for host in ["127.0.0.1", "localhost", "10.0.2.2"]
            .into_iter()
            .chain(extra_hosts.iter().copied())
        {
            if !allowed_hosts.iter().any(|h| h == host) {
                allowed_hosts.push(host.to_owned());
            }
        }
        Self {
            require_https: false,
            allowed_hosts,
        }
    }
}

/// Cryptographic authenticity verification outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum SignatureStatus {
    /// `updates.json.sig` verified cleanly against an embedded trusted Ed25519 key.
    Verified { key_id: String },
    /// Release does not publish a signed `updates.json.sig` (e.g. legacy v1.0.0 / v1.1.0).
    UnsignedLegacy,
    /// `updates.json.sig` is present, but its `key_id` is not in the trusted keyring.
    UntrustedKey { key_id: String },
    /// Cryptographic verification failed (tampered manifest or forged signature).
    Invalid { reason: String },
}

impl SignatureStatus {
    pub fn is_verified(&self) -> bool {
        matches!(self, Self::Verified { .. })
    }

    pub fn display_pt_br(&self) -> String {
        match self {
            Self::Verified { key_id } => format!("Assinatura Ed25519 válida (chave {key_id})"),
            Self::UnsignedLegacy => "Sem assinatura Ed25519 (release legada)".to_owned(),
            Self::UntrustedKey { key_id } => {
                format!("Chave pública não reconhecida ({key_id}) — instalação bloqueada")
            }
            Self::Invalid { reason } => format!("Assinatura inválida: {reason}"),
        }
    }
}

/// File integrity verification outcome.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum IntegrityStatus {
    Pending,
    Verified { sha256: String, size: u64 },
    Unavailable,
    Failed { reason: String },
}

impl IntegrityStatus {
    pub fn is_verified(&self) -> bool {
        matches!(self, Self::Verified { .. })
    }

    pub fn display_pt_br(&self) -> String {
        match self {
            Self::Pending => "Aguardando download para validar SHA-256".to_owned(),
            Self::Verified { sha256, .. } => {
                let short = &sha256[..sha256.len().min(12)];
                format!("Integridade SHA-256 verificada ({short}…)")
            }
            Self::Unavailable => "Digest SHA-256 indisponível nesta release".to_owned(),
            Self::Failed { reason } => format!("Falha de integridade: {reason}"),
        }
    }
}

/// Explicit authenticity policy governing when automatic in-app installation is permitted.
///
/// By default (`require_signed_manifest = true`), ControLAB NEVER installs a package
/// whose manifest signature cannot be cryptographically verified against a trusted Ed25519 key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticityPolicy {
    pub require_signed_manifest: bool,
    pub trusted_keys: Vec<TrustedPublicKey>,
}

impl Default for AuthenticityPolicy {
    fn default() -> Self {
        Self::production()
    }
}

impl AuthenticityPolicy {
    /// Production policy: requires valid Ed25519 signature + SHA-256 before in-app installation.
    ///
    /// Public keys can be injected at compile time via `CONTROLAB_UPDATER_PUBLIC_KEYS`
    /// (`key_id:base64,key_id2:base64` or single base64 key whose key_id is derived automatically).
    pub fn production() -> Self {
        let mut trusted_keys = Vec::new();
        if let Some(raw) = option_env!("CONTROLAB_UPDATER_PUBLIC_KEYS") {
            trusted_keys.extend(parse_public_keys_spec(raw));
        }
        Self {
            require_signed_manifest: true,
            trusted_keys,
        }
    }

    pub fn with_trusted_keys(keys: Vec<TrustedPublicKey>) -> Self {
        Self {
            require_signed_manifest: true,
            trusted_keys: keys,
        }
    }

    /// Returns `Ok(())` when the verified integrity + signature combination authorizes installation.
    pub fn authorize_install(
        &self,
        integrity: &IntegrityStatus,
        signature: &SignatureStatus,
    ) -> Result<(), String> {
        if !integrity.is_verified() {
            return Err(
                "Instalação bloqueada: a integridade SHA-256 do instalador não foi verificada."
                    .into(),
            );
        }
        match signature {
            SignatureStatus::Verified { .. } => Ok(()),
            SignatureStatus::Invalid { reason } => Err(format!(
                "Instalação bloqueada: assinatura criptográfica inválida ({reason})."
            )),
            SignatureStatus::UntrustedKey { key_id } => Err(format!(
                "Instalação bloqueada: a assinatura usa uma chave não confiável ({key_id})."
            )),
            SignatureStatus::UnsignedLegacy => {
                if self.require_signed_manifest {
                    Err(
                        "Instalação automática bloqueada pela política de segurança: esta release não possui manifesto assinado (updates.json.sig). Baixe manualmente pelo GitHub Releases se desejar."
                            .into(),
                    )
                } else {
                    Ok(())
                }
            }
        }
    }
}

/// Parses `CONTROLAB_UPDATER_PUBLIC_KEYS` (`base64` or `id:base64,id2:base64`).
pub fn parse_public_keys_spec(spec: &str) -> Vec<TrustedPublicKey> {
    let mut keys = Vec::new();
    for entry in spec.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if let Some((id, b64)) = entry.split_once(':') {
            let id = id.trim();
            let b64 = b64.trim();
            if !id.is_empty() && !b64.is_empty() {
                keys.push(TrustedPublicKey {
                    key_id: id.to_owned(),
                    public_key_b64: b64.to_owned(),
                });
            }
        } else if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(entry)
            && raw.len() == 32
        {
            keys.push(TrustedPublicKey {
                key_id: compute_key_id(&raw),
                public_key_b64: entry.to_owned(),
            });
        }
    }
    keys
}

/// Computes the deterministic 16-hex-char `key_id` for an Ed25519 public key.
pub fn compute_key_id(public_key_bytes: &[u8]) -> String {
    let digest = Sha256::digest(public_key_bytes);
    hex::encode(&digest[..8])
}

/// Computes lowercase hex SHA-256 of a byte slice.
pub fn sha256_bytes(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

/// Computes streaming lowercase hex SHA-256 and byte length of a file on disk.
pub fn sha256_file(path: &Path) -> Result<(String, u64), String> {
    let file = File::open(path).map_err(|err| {
        format!(
            "Não foi possível abrir '{}' para verificação: {err}",
            path.display()
        )
    })?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|err| format!("Erro ao ler '{}' durante SHA-256: {err}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    Ok((hex::encode(hasher.finalize()), total))
}

/// Verifies that `path` matches the expected SHA-256 digest and optional exact byte length.
pub fn verify_file_integrity(
    path: &Path,
    expected_sha256: &str,
    expected_size: Option<u64>,
) -> Result<IntegrityStatus, String> {
    let expected_lower = expected_sha256.trim().to_ascii_lowercase();
    if !is_valid_sha256_hex(&expected_lower) {
        return Err("Digest SHA-256 esperado é inválido.".into());
    }
    let (actual_sha256, actual_size) = sha256_file(path)?;
    if let Some(expected_len) = expected_size
        && actual_size != expected_len
    {
        return Err(format!(
            "Tamanho do arquivo divergente: esperado {expected_len} bytes, obtido {actual_size} bytes."
        ));
    }
    if actual_sha256 != expected_lower {
        return Err(format!(
            "Hash SHA-256 divergente (esperado {expected_lower}, obtido {actual_sha256})."
        ));
    }
    Ok(IntegrityStatus::Verified {
        sha256: actual_sha256,
        size: actual_size,
    })
}

/// Generates a fresh Ed25519 PKCS#8 keypair using OS CSPRNG.
pub fn generate_ed25519_keypair() -> Result<GeneratedKeypair, String> {
    let rng = SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng)
        .map_err(|_| "Falha ao gerar par de chaves Ed25519.".to_owned())?;
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
        .map_err(|_| "Falha ao carregar chave Ed25519 recém-gerada.".to_owned())?;
    let pub_bytes = pair.public_key().as_ref();
    let b64 = base64::engine::general_purpose::STANDARD;
    Ok(GeneratedKeypair {
        key_id: compute_key_id(pub_bytes),
        public_key_b64: b64.encode(pub_bytes),
        private_pkcs8_b64: b64.encode(pkcs8.as_ref()),
    })
}

/// Signs raw `updates.json` bytes with an Ed25519 PKCS#8 private key (base64).
pub fn sign_manifest_bytes(
    manifest_bytes: &[u8],
    private_pkcs8_b64: &str,
) -> Result<ManifestSignature, String> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let pkcs8_bytes = b64
        .decode(private_pkcs8_b64.trim())
        .map_err(|err| format!("Chave privada Ed25519 (base64) inválida: {err}"))?;
    let pair = Ed25519KeyPair::from_pkcs8(&pkcs8_bytes)
        .or_else(|_| Ed25519KeyPair::from_pkcs8_maybe_unchecked(&pkcs8_bytes))
        .map_err(|_| "Chave privada Ed25519 PKCS#8 inválida.".to_owned())?;
    let key_id = compute_key_id(pair.public_key().as_ref());
    let signature = pair.sign(manifest_bytes);
    Ok(ManifestSignature {
        schema_version: crate::manifest::MANIFEST_SCHEMA_VERSION,
        algorithm: "Ed25519".to_owned(),
        key_id,
        manifest_sha256: sha256_bytes(manifest_bytes),
        signature_b64: b64.encode(signature.as_ref()),
    })
}

/// Extracts the public key (`TrustedPublicKey`) from a PKCS#8 Ed25519 private key (base64).
pub fn public_key_from_private_pkcs8(private_pkcs8_b64: &str) -> Result<TrustedPublicKey, String> {
    let b64 = base64::engine::general_purpose::STANDARD;
    let pkcs8_bytes = b64
        .decode(private_pkcs8_b64.trim())
        .map_err(|err| format!("Chave privada Ed25519 (base64) inválida: {err}"))?;
    let pair = Ed25519KeyPair::from_pkcs8(&pkcs8_bytes)
        .or_else(|_| Ed25519KeyPair::from_pkcs8_maybe_unchecked(&pkcs8_bytes))
        .map_err(|_| "Chave privada Ed25519 PKCS#8 inválida.".to_owned())?;
    let pub_bytes = pair.public_key().as_ref();
    Ok(TrustedPublicKey {
        key_id: compute_key_id(pub_bytes),
        public_key_b64: b64.encode(pub_bytes),
    })
}

/// Verifies `updates.json` bytes against `updates.json.sig` and the trusted Ed25519 keyring.
pub fn verify_manifest_signature(
    manifest_bytes: &[u8],
    sig: &ManifestSignature,
    trusted_keys: &[TrustedPublicKey],
) -> SignatureStatus {
    if sig.schema_version != crate::manifest::MANIFEST_SCHEMA_VERSION {
        return SignatureStatus::Invalid {
            reason: format!(
                "Versão de esquema de assinatura não suportada ({}).",
                sig.schema_version
            ),
        };
    }
    if sig.algorithm != "Ed25519" {
        return SignatureStatus::Invalid {
            reason: format!(
                "Algoritmo de assinatura não suportado: '{}'.",
                sig.algorithm
            ),
        };
    }
    let actual_manifest_hash = sha256_bytes(manifest_bytes);
    if !sig
        .manifest_sha256
        .eq_ignore_ascii_case(&actual_manifest_hash)
    {
        return SignatureStatus::Invalid {
            reason: "Digest SHA-256 do manifesto diverge da assinatura.".into(),
        };
    }
    let Some(trusted) = trusted_keys.iter().find(|k| k.key_id == sig.key_id) else {
        return SignatureStatus::UntrustedKey {
            key_id: sig.key_id.clone(),
        };
    };
    let b64 = base64::engine::general_purpose::STANDARD;
    let Ok(pub_bytes) = b64.decode(trusted.public_key_b64.trim()) else {
        return SignatureStatus::Invalid {
            reason: "Chave pública embarcada inválida.".into(),
        };
    };
    let Ok(sig_bytes) = b64.decode(sig.signature_b64.trim()) else {
        return SignatureStatus::Invalid {
            reason: "Assinatura base64 malformada.".into(),
        };
    };
    let public_key = UnparsedPublicKey::new(&ED25519, &pub_bytes);
    match public_key.verify(manifest_bytes, &sig_bytes) {
        Ok(()) => SignatureStatus::Verified {
            key_id: sig.key_id.clone(),
        },
        Err(_) => SignatureStatus::Invalid {
            reason: "Verificação criptográfica Ed25519 falhou (manifesto adulterado ou assinatura forjada).".into(),
        },
    }
}

/// Validates that a string is a 64-character lowercase/hexadecimal SHA-256 digest.
pub fn is_valid_sha256_hex(value: &str) -> bool {
    value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Rejects path traversal or control characters in artifact filenames.
pub fn validate_filename(name: &str) -> Result<(), String> {
    if name.is_empty()
        || name.len() > 200
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || name.bytes().any(|b| b < 0x20 || b == 0x7f)
    {
        return Err(format!("Nome de arquivo inseguro ou inválido: '{name}'."));
    }
    Ok(())
}

/// Validates URL scheme and host against `UrlPolicy`, rejecting credentials and unauthorized hosts.
pub fn validate_download_url(url: &str, policy: &UrlPolicy) -> Result<(), String> {
    let trimmed = url.trim();
    let (scheme, rest) = trimmed
        .split_once("://")
        .ok_or_else(|| format!("URL inválida (sem esquema): '{url}'."))?;
    let scheme_lower = scheme.to_ascii_lowercase();
    if policy.require_https {
        if scheme_lower != "https" {
            return Err(format!("URL não autorizada (exigido HTTPS): '{url}'."));
        }
    } else if scheme_lower != "https" && scheme_lower != "http" {
        return Err(format!("Esquema de URL não suportado: '{scheme}'."));
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err(format!(
            "Autoridade de URL inválida ou com credenciais: '{url}'."
        ));
    }
    // Handle IPv6 bracket notation or host:port
    let host = if let Some(stripped) = authority.strip_prefix('[') {
        stripped.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    }
    .to_ascii_lowercase();

    if host.is_empty() {
        return Err(format!("Host ausente na URL: '{url}'."));
    }
    if !policy.allowed_hosts.iter().any(|allowed| allowed == &host) {
        return Err(format!(
            "Host não autorizado para download de atualizações: '{host}'."
        ));
    }
    Ok(())
}
