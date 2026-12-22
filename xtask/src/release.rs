//! Release security tooling: Ed25519 keygen, `SHA256SUMS.txt` + signed `updates.json`
//! generation, and independent pre-publish release verification.

use controlab_updater::{
    ArtifactFormat, ArtifactSignatureInfo, CHECKSUMS_FILENAME, Channel, DEFAULT_REPOSITORY_URL,
    MANIFEST_FILENAME, MANIFEST_SCHEMA_VERSION, MANIFEST_SIGNATURE_FILENAME, ManifestArtifact,
    ManifestSignature, MinSystemRequirements, Platform, SignatureStatus, UpdateManifest, UrlPolicy,
    android_version_code, classify_filename, format_sha256sums, generate_ed25519_keypair,
    installer::android::ANDROID_APPLICATION_ID, parse_public_keys_spec, parse_semver,
    parse_sha256sums, public_key_from_private_pkcs8, sha256_file, sign_manifest_bytes,
    verify_manifest_signature,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, String>;

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub fn run_release_command(root: &Path, command: &str, args: &[String]) -> Result<()> {
    if args.iter().any(|a| a == "--help" || a == "-h") {
        let usage = match command {
            "updater-keygen" => "updater-keygen --output-dir DIR",
            "release-manifest" => {
                "release-manifest --dir DIR --version X.Y.Z [--tag vX.Y.Z] [--commit SHA] [--channel stable|beta|test] [--base-url URL] [--published-at RFC3339] [--notes-file PATH] [--android-abis arm64-v8a] [--apk-cert-sha256 HEX] [--glibc 2.39] [--sign-key-env VAR | --sign-key-file PATH] [--allow-insecure-url]"
            }
            "verify-release" => {
                "verify-release --dir DIR [--public-key SPEC] [--require-signature] [--allow-insecure-url]"
            }
            _ => return Err(format!("Comando desconhecido: {command}")),
        };
        println!("Uso: cargo xtask {usage}");
        return Ok(());
    }
    match command {
        "updater-keygen" => updater_keygen(root, args),
        "release-manifest" => release_manifest(args),
        "verify-release" => verify_release(args),
        _ => Err(format!("Comando desconhecido: {command}")),
    }
}

fn parse_opts(args: &[String]) -> Result<(BTreeMap<String, String>, Vec<String>)> {
    let mut values = BTreeMap::new();
    let mut flags = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if let Some((k, v)) = arg.split_once('=') {
            values.insert(k.to_owned(), v.to_owned());
        } else if matches!(arg.as_str(), "--require-signature" | "--allow-insecure-url") {
            flags.push(arg.clone());
        } else if arg.starts_with("--") {
            let val = args
                .get(i + 1)
                .ok_or_else(|| format!("Valor ausente para {arg}"))?;
            values.insert(arg.clone(), val.clone());
            i += 1;
        } else {
            return Err(format!("Argumento inesperado: {arg}"));
        }
        i += 1;
    }
    Ok((values, flags))
}

fn updater_keygen(root: &Path, args: &[String]) -> Result<()> {
    let (opts, _) = parse_opts(args)?;
    let out_raw = opts
        .get("--output-dir")
        .ok_or("--output-dir obrigatório (escolha uma pasta FORA do repositório Git)")?;
    let out_dir = PathBuf::from(out_raw);
    fs::create_dir_all(&out_dir).map_err(err)?;
    let canonical_out = fs::canonicalize(&out_dir).map_err(err)?;
    let canonical_root = fs::canonicalize(root).map_err(err)?;
    if canonical_out.starts_with(&canonical_root) || canonical_root.starts_with(&canonical_out) {
        return Err(
            "Recusado gerar chave privada dentro do repositório Git. Escolha uma pasta externa segura."
                .into(),
        );
    }

    let kp = generate_ed25519_keypair()?;
    let priv_path = canonical_out.join("updater-ed25519-private.pkcs8.b64");
    let pub_path = canonical_out.join("updater-ed25519-public.json");

    fs::write(&priv_path, format!("{}\n", kp.private_pkcs8_b64)).map_err(err)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&priv_path, fs::Permissions::from_mode(0o600)).map_err(err)?;
    }

    let pub_doc = json!({
        "algorithm": "Ed25519",
        "key_id": kp.key_id,
        "public_key_b64": kp.public_key_b64,
        "env_spec": format!("{}:{}", kp.key_id, kp.public_key_b64),
    });
    fs::write(
        &pub_path,
        format!("{}\n", serde_json::to_string_pretty(&pub_doc).map_err(err)?),
    )
    .map_err(err)?;

    println!("Par de chaves Ed25519 gerado com segurança:");
    println!("  key_id: {}", kp.key_id);
    println!(
        "  chave pública (env_spec): {}:{}",
        kp.key_id, kp.public_key_b64
    );
    println!("  arquivo público: {}", pub_path.display());
    println!(
        "  chave privada (NUNCA versione no Git): {}",
        priv_path.display()
    );
    Ok(())
}

fn release_manifest(args: &[String]) -> Result<()> {
    let (opts, flags) = parse_opts(args)?;
    let dir = PathBuf::from(opts.get("--dir").ok_or("--dir obrigatório")?);
    if !dir.is_dir() {
        return Err(format!(
            "Diretório de release inexistente: {}",
            dir.display()
        ));
    }
    let version_raw = opts.get("--version").ok_or("--version obrigatório")?;
    let version = parse_semver(version_raw)?;
    let tag = opts
        .get("--tag")
        .cloned()
        .unwrap_or_else(|| format!("v{version}"));
    let commit = opts
        .get("--commit")
        .cloned()
        .or_else(|| env::var("GITHUB_SHA").ok())
        .unwrap_or_else(|| "unknown".into());
    let channel = opts
        .get("--channel")
        .and_then(|c| Channel::parse_str(c))
        .unwrap_or(Channel::Stable);
    let base_url = opts
        .get("--base-url")
        .cloned()
        .unwrap_or_else(|| format!("{DEFAULT_REPOSITORY_URL}/releases/download/{tag}"))
        .trim_end_matches('/')
        .to_owned();
    let published_at = opts
        .get("--published-at")
        .cloned()
        .unwrap_or_else(|| "2026-11-19T00:00:00Z".into());
    let release_notes = if let Some(notes_path) = opts.get("--notes-file") {
        fs::read_to_string(notes_path).map_err(err)?
    } else {
        opts.get("--notes").cloned().unwrap_or_default()
    };
    let android_abis: Vec<String> = opts
        .get("--android-abis")
        .map(String::as_str)
        .unwrap_or("arm64-v8a")
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let apk_cert_sha256 = opts
        .get("--apk-cert-sha256")
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let glibc = opts
        .get("--glibc")
        .cloned()
        .unwrap_or_else(|| "2.39".into());

    let private_key_b64 = if let Some(env_var) = opts.get("--sign-key-env") {
        env::var(env_var).ok().filter(|v| !v.trim().is_empty())
    } else if let Some(key_file) = opts.get("--sign-key-file") {
        Some(fs::read_to_string(key_file).map_err(err)?.trim().to_owned())
    } else {
        None
    };

    let key_id = match private_key_b64.as_deref() {
        Some(priv_b64) => public_key_from_private_pkcs8(priv_b64)?.key_id,
        None => String::new(),
    };

    let mut entries: Vec<PathBuf> = fs::read_dir(&dir)
        .map_err(err)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file())
        .collect();
    entries.sort();

    let mut checksums = BTreeMap::new();
    let mut artifacts = Vec::new();
    let android_vc = android_version_code(&version)?;

    for path in entries {
        let Some(filename) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if matches!(
            filename,
            MANIFEST_FILENAME | MANIFEST_SIGNATURE_FILENAME | CHECKSUMS_FILENAME
        ) {
            continue;
        }
        let Some((platform, arch, format)) = classify_filename(filename) else {
            continue;
        };
        let (sha256, size) = sha256_file(&path)?;
        checksums.insert(filename.to_owned(), sha256.clone());

        let min_system = match platform {
            Platform::Linux => MinSystemRequirements {
                glibc: Some(glibc.clone()),
                ..Default::default()
            },
            Platform::Windows => MinSystemRequirements {
                windows_min: Some("Windows 10 x64".into()),
                ..Default::default()
            },
            Platform::Android => MinSystemRequirements {
                android_min_sdk: Some(24),
                android_application_id: Some(ANDROID_APPLICATION_ID.into()),
                android_version_code: Some(android_vc),
                android_abis: if filename.to_ascii_lowercase().contains("x86_64") {
                    vec!["x86_64".into()]
                } else {
                    android_abis.clone()
                },
                ..Default::default()
            },
            _ => MinSystemRequirements::default(),
        };

        let signature = match format {
            ArtifactFormat::Apk => ArtifactSignatureInfo {
                android_cert_sha256: apk_cert_sha256.clone(),
                authenticode_signed: false,
                authenticode_subject: None,
            },
            ArtifactFormat::Nsis => ArtifactSignatureInfo {
                android_cert_sha256: None,
                // Never claim Authenticode signing without a verified certificate!
                authenticode_signed: false,
                authenticode_subject: None,
            },
            _ => ArtifactSignatureInfo::default(),
        };

        artifacts.push(ManifestArtifact {
            platform,
            arch,
            format,
            filename: filename.to_owned(),
            url: format!("{base_url}/{filename}"),
            size,
            sha256,
            min_system,
            signature,
        });
    }

    if artifacts.is_empty() {
        return Err(format!(
            "Nenhum instalador encontrado em {} (.deb, .rpm, .AppImage, .exe, .apk).",
            dir.display()
        ));
    }

    let url_policy = if flags.iter().any(|f| f == "--allow-insecure-url") {
        UrlPolicy::isolated_test(&[])
    } else {
        UrlPolicy::production()
    };

    let manifest = UpdateManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        app: "ControLAB".into(),
        version: version.to_string(),
        tag,
        commit,
        channel,
        published_at,
        release_notes,
        key_id,
        artifacts,
    };
    manifest.validate(&url_policy)?;

    // Write SHA256SUMS.txt
    let sums_path = dir.join(CHECKSUMS_FILENAME);
    fs::write(&sums_path, format_sha256sums(&checksums)).map_err(err)?;

    // Write updates.json
    let manifest_bytes = format!(
        "{}\n",
        serde_json::to_string_pretty(&manifest).map_err(err)?
    )
    .into_bytes();
    let manifest_path = dir.join(MANIFEST_FILENAME);
    fs::write(&manifest_path, &manifest_bytes).map_err(err)?;

    // Optionally sign updates.json -> updates.json.sig
    if let Some(priv_b64) = private_key_b64.as_deref() {
        let sig = sign_manifest_bytes(&manifest_bytes, priv_b64)?;
        let sig_path = dir.join(MANIFEST_SIGNATURE_FILENAME);
        fs::write(
            &sig_path,
            format!("{}\n", serde_json::to_string_pretty(&sig).map_err(err)?),
        )
        .map_err(err)?;
        println!(
            "Manifesto assinado gerado: {} + {} + {} (key_id={})",
            sums_path.display(),
            manifest_path.display(),
            sig_path.display(),
            sig.key_id
        );
    } else {
        println!(
            "Manifesto não assinado gerado: {} + {} (forneça --sign-key-env ou --sign-key-file para assinar)",
            sums_path.display(),
            manifest_path.display()
        );
    }

    Ok(())
}

fn verify_release(args: &[String]) -> Result<()> {
    let (opts, flags) = parse_opts(args)?;
    let dir = PathBuf::from(opts.get("--dir").ok_or("--dir obrigatório")?);
    let require_sig = flags.iter().any(|f| f == "--require-signature");
    let url_policy = if flags.iter().any(|f| f == "--allow-insecure-url") {
        UrlPolicy::isolated_test(&[])
    } else {
        UrlPolicy::production()
    };

    // 1. Verify SHA256SUMS.txt against every referenced file on disk.
    let sums_path = dir.join(CHECKSUMS_FILENAME);
    let sums_text = fs::read_to_string(&sums_path)
        .map_err(|e| format!("{} ausente ou ilegível: {e}", sums_path.display()))?;
    let sums = parse_sha256sums(&sums_text)?;
    if sums.is_empty() {
        return Err("SHA256SUMS.txt está vazio.".into());
    }
    for (filename, expected_hash) in &sums {
        let file_path = dir.join(filename);
        let (actual_hash, _) = sha256_file(&file_path)?;
        if actual_hash != *expected_hash {
            return Err(format!(
                "SHA256SUMS.txt divergente para {filename}: esperado {expected_hash}, obtido {actual_hash}"
            ));
        }
    }

    // 2. Verify updates.json schema + cross-check every artifact on disk and in SHA256SUMS.txt.
    let manifest_path = dir.join(MANIFEST_FILENAME);
    let manifest_bytes = fs::read(&manifest_path)
        .map_err(|e| format!("{} ausente ou ilegível: {e}", manifest_path.display()))?;
    let manifest: UpdateManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| format!("updates.json inválido: {e}"))?;
    let version = manifest.validate(&url_policy)?;

    for artifact in &manifest.artifacts {
        let path = dir.join(&artifact.filename);
        let (actual_hash, actual_size) = sha256_file(&path)?;
        if actual_size != artifact.size {
            return Err(format!(
                "Tamanho de {} diverge em updates.json (esperado {}, disco {}).",
                artifact.filename, artifact.size, actual_size
            ));
        }
        if !actual_hash.eq_ignore_ascii_case(&artifact.sha256) {
            return Err(format!(
                "SHA-256 de {} diverge em updates.json.",
                artifact.filename
            ));
        }
        let sum_entry = sums.get(&artifact.filename).ok_or_else(|| {
            format!(
                "Artefato {} listado em updates.json está ausente de SHA256SUMS.txt.",
                artifact.filename
            )
        })?;
        if !sum_entry.eq_ignore_ascii_case(&artifact.sha256) {
            return Err(format!(
                "SHA-256 de {} diverge entre updates.json e SHA256SUMS.txt.",
                artifact.filename
            ));
        }
    }

    // 3. Verify updates.json.sig (mandatory when --require-signature is set).
    let sig_path = dir.join(MANIFEST_SIGNATURE_FILENAME);
    let pub_spec = opts
        .get("--public-key")
        .cloned()
        .or_else(|| env::var("CONTROLAB_UPDATER_PUBLIC_KEYS").ok())
        .unwrap_or_default();
    let trusted = parse_public_keys_spec(&pub_spec);

    let sig_summary = if sig_path.is_file() {
        let sig_bytes = fs::read(&sig_path).map_err(err)?;
        let sig: ManifestSignature = serde_json::from_slice(&sig_bytes)
            .map_err(|e| format!("updates.json.sig inválido: {e}"))?;
        if trusted.is_empty() {
            return Err(
                "updates.json.sig presente, mas nenhuma chave pública foi informada (--public-key ou CONTROLAB_UPDATER_PUBLIC_KEYS)."
                    .into(),
            );
        }
        match verify_manifest_signature(&manifest_bytes, &sig, &trusted) {
            SignatureStatus::Verified { key_id } => format!("Ed25519 VERIFICADA (key_id={key_id})"),
            other => {
                return Err(format!(
                    "Falha na verificação de updates.json.sig: {}",
                    other.display_pt_br()
                ));
            }
        }
    } else if require_sig {
        return Err(format!(
            "Assinatura obrigatória ausente: {} não encontrado.",
            sig_path.display()
        ));
    } else {
        "NÃO ASSINADA (modo permissivo sem --require-signature)".into()
    };

    println!(
        "Release v{version} verificada: {} artefatos, SHA256SUMS.txt OK, updates.json OK, assinatura: {sig_summary}",
        manifest.artifacts.len()
    );
    Ok(())
}
