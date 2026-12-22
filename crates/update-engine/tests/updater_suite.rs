//! Deterministic automated test suite for `controlab-updater`.
//!
//! Uses an isolated local `TcpListener` HTTP server and mock OS probes/bridges;
//! never depends on the public GitHub API.

use controlab_updater::{
    Arch, ArtifactFormat, ArtifactSignatureInfo, AuthenticityPolicy, Channel, CheckConfig,
    CheckResult, DetectionProbe, EnvironmentInfo, FailureStage, InstallFormat, InstallOutcome,
    InstallRequest, IntegrityStatus, MANIFEST_SCHEMA_VERSION, ManifestArtifact,
    MinSystemRequirements, Platform, ReleaseAssetInfo, SelectedArtifact, ServiceConfig,
    SignatureStatus, TrustedPublicKey, UpdateCheckCache, UpdateError, UpdateEvent, UpdateManifest,
    UpdateService, UpdaterState, UrlPolicy, allowed_in_channel, android_version_code,
    check_for_updates, cleanup_stale_partials, detect_from_probe,
    downloader::download_and_verify,
    format_date_br, format_sha256sums, generate_ed25519_keypair, install_verified,
    installer::{
        android::{
            ANDROID_APPLICATION_ID, AndroidInstallBridge, AndroidInstallStatus,
            AndroidSessionStart, ApkInspection, install_android, status_to_error,
        },
        linux::{AppImageSwapRequest, execute_appimage_swap, parse_appimage_swap_args},
        windows::build_nsis_args,
    },
    is_downgrade, is_newer, parse_semver, parse_sha256sums, select_from_github_assets,
    select_from_manifest, sha256_bytes, should_auto_check, sign_manifest_bytes,
    validate_download_url, validate_filename, verify_file_integrity, verify_manifest_signature,
};
use serde_json::json;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

static TEMP_SEQ: AtomicUsize = AtomicUsize::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "controlab-updater-test-{prefix}-{}-{}",
            std::process::id(),
            TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone)]
struct MockResponse {
    status: u16,
    reason: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
    /// If set, closes the socket after sending only `truncate_at` bytes of `body` while still advertising full Content-Length.
    truncate_at: Option<usize>,
    /// Delay per chunk for testing cancellation.
    chunk_delay_ms: u64,
}

impl MockResponse {
    fn ok_bytes(body: Vec<u8>) -> Self {
        Self {
            status: 200,
            reason: "OK".into(),
            headers: vec![("Content-Type".into(), "application/octet-stream".into())],
            body,
            truncate_at: None,
            chunk_delay_ms: 0,
        }
    }

    fn ok_json(body: Vec<u8>) -> Self {
        Self {
            status: 200,
            reason: "OK".into(),
            headers: vec![("Content-Type".into(), "application/json".into())],
            body,
            truncate_at: None,
            chunk_delay_ms: 0,
        }
    }

    fn status(status: u16, reason: &str, body: &str) -> Self {
        Self {
            status,
            reason: reason.into(),
            headers: vec![("Content-Type".into(), "application/json".into())],
            body: body.as_bytes().to_vec(),
            truncate_at: None,
            chunk_delay_ms: 0,
        }
    }

    fn with_header(mut self, k: &str, v: &str) -> Self {
        self.headers.push((k.into(), v.into()));
        self
    }
}

type RouteHandler = Arc<dyn Fn(&str, &HashMap<String, String>) -> MockResponse + Send + Sync>;

struct MockServer {
    base_url: String,
    stop: Arc<AtomicBool>,
    handle: Option<thread::JoinHandle<()>>,
}

impl MockServer {
    fn start(routes: HashMap<String, MockResponse>) -> Self {
        Self::start_dynamic(Arc::new(move |path, _headers| {
            routes.get(path).cloned().unwrap_or_else(|| {
                MockResponse::status(404, "Not Found", r#"{"message":"Not Found"}"#)
            })
        }))
    }

    fn start_dynamic(handler: RouteHandler) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = stop.clone();

        let handle = thread::spawn(move || {
            while !stop_flag.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let h = handler.clone();
                        thread::spawn(move || handle_client(stream, h));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
        });

        Self {
            base_url: format!("http://127.0.0.1:{}", addr.port()),
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn handle_client(mut stream: TcpStream, handler: RouteHandler) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).is_err() || request_line.is_empty() {
        return;
    }
    let path = request_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("/")
        .to_owned();
    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() || line.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_owned());
        }
    }
    let resp = handler(&path, &headers);
    let advertised_len = resp.body.len();
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        resp.status, resp.reason, advertised_len
    );
    for (k, v) in &resp.headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    if stream.write_all(head.as_bytes()).is_err() {
        return;
    }
    let to_send = match resp.truncate_at {
        Some(limit) => &resp.body[..limit.min(resp.body.len())],
        None => &resp.body[..],
    };
    if resp.chunk_delay_ms > 0 {
        for chunk in to_send.chunks(16 * 1024) {
            if stream.write_all(chunk).is_err() {
                return;
            }
            let _ = stream.flush();
            thread::sleep(Duration::from_millis(resp.chunk_delay_ms));
        }
    } else {
        let _ = stream.write_all(to_send);
    }
    let _ = stream.flush();
}

fn linux_env(format: InstallFormat, arch: Arch, appimage_path: Option<PathBuf>) -> EnvironmentInfo {
    EnvironmentInfo {
        platform: Platform::Linux,
        arch,
        install_format: format,
        current_exe: Some(PathBuf::from("/opt/controlab/controlab")),
        appimage_path,
        install_dir: Some(PathBuf::from("/opt/controlab")),
        os_detail: "Fedora Linux 45".into(),
        android_abis: vec![],
        android_sdk_int: None,
        android_version_code: None,
        android_signing_cert_sha256: None,
    }
}

fn build_signed_manifest_fixture(
    base_url: &str,
    version: &str,
    payload: &[u8],
    format: ArtifactFormat,
    platform: Platform,
    arch: Arch,
    filename: &str,
) -> (Vec<u8>, Vec<u8>, TrustedPublicKey, String) {
    let keypair = generate_ed25519_keypair().unwrap();
    let sha = sha256_bytes(payload);
    let manifest = UpdateManifest {
        schema_version: MANIFEST_SCHEMA_VERSION,
        app: "ControLAB".into(),
        version: version.into(),
        tag: format!("v{version}"),
        commit: "0123456789abcdef0123456789abcdef01234567".into(),
        channel: Channel::Stable,
        published_at: "2026-11-20T12:00:00Z".into(),
        release_notes: "Notas de teste automatizado.".into(),
        key_id: keypair.key_id.clone(),
        artifacts: vec![ManifestArtifact {
            platform,
            arch,
            format,
            filename: filename.into(),
            url: format!("{base_url}/downloads/{filename}"),
            size: payload.len() as u64,
            sha256: sha.clone(),
            min_system: MinSystemRequirements {
                glibc: (platform == Platform::Linux).then(|| "2.39".into()),
                windows_min: (platform == Platform::Windows).then(|| "Windows 10 x64".into()),
                android_min_sdk: (platform == Platform::Android).then_some(24),
                android_application_id: (platform == Platform::Android)
                    .then(|| ANDROID_APPLICATION_ID.into()),
                android_version_code: (platform == Platform::Android)
                    .then(|| android_version_code(&parse_semver(version).unwrap()).unwrap()),
                android_abis: if platform == Platform::Android {
                    vec![arch.android_abi().into()]
                } else {
                    vec![]
                },
            },
            signature: ArtifactSignatureInfo::default(),
        }],
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest).unwrap();
    let sig = sign_manifest_bytes(&manifest_bytes, &keypair.private_pkcs8_b64).unwrap();
    let sig_bytes = serde_json::to_vec_pretty(&sig).unwrap();
    let pubkey = TrustedPublicKey {
        key_id: keypair.key_id,
        public_key_b64: keypair.public_key_b64,
    };
    (manifest_bytes, sig_bytes, pubkey, sha)
}

#[test]
fn semver_comparison_prereleases_and_android_version_code() {
    let v1_0_0 = parse_semver("v1.0.0").unwrap();
    let v1_1_0 = parse_semver("1.1.0").unwrap();
    let v1_2_0_rc1 = parse_semver("v1.2.0-rc.1").unwrap();
    let v1_2_0 = parse_semver("1.2.0").unwrap();
    let v1_10_0 = parse_semver("v1.10.0+build.42").unwrap();

    assert!(is_newer(&v1_1_0, &v1_0_0));
    assert!(is_downgrade(&v1_0_0, &v1_1_0));
    assert!(is_newer(&v1_2_0, &v1_2_0_rc1));
    assert!(is_newer(&v1_10_0, &v1_2_0));
    assert!(!is_newer(&v1_1_0, &v1_1_0));

    assert!(allowed_in_channel(&v1_2_0, Channel::Stable));
    assert!(!allowed_in_channel(&v1_2_0_rc1, Channel::Stable));
    assert!(allowed_in_channel(&v1_2_0_rc1, Channel::Beta));
    assert!(parse_semver("1.1").is_err());

    // Monotonic collision-free Android versionCode strictly exceeds legacy v1.1.0 (10100).
    let c110 = android_version_code(&v1_1_0).unwrap();
    let c111 = android_version_code(&parse_semver("1.1.1").unwrap()).unwrap();
    let c120 = android_version_code(&v1_2_0).unwrap();
    let c1100 = android_version_code(&parse_semver("1.10.0").unwrap()).unwrap();
    assert!(c110 > 10_100);
    assert!(c110 < c111 && c111 < c120 && c120 < c1100);
    // Reject out-of-range minor/patch that could collide.
    assert!(android_version_code(&parse_semver("1.1000.0").unwrap()).is_err());
    assert!(android_version_code(&parse_semver("1.0.1000").unwrap()).is_err());

    assert_eq!(format_date_br("2026-11-19T18:35:08Z"), "19/11/2026");
    assert_eq!(format_date_br("invalid"), "");
    assert!(should_auto_check(true, 100, 100 + 86_400));
    assert!(!should_auto_check(true, 100, 100 + 3_600));
    assert!(!should_auto_check(false, 0, 999_999));
}

#[test]
fn platform_detection_prioritizes_appimage_over_distro_packages() {
    // Even if rpm/dpkg claim something else, APPIMAGE env var MUST win.
    let env = detect_from_probe(DetectionProbe {
        platform: Some(Platform::Linux),
        arch: Some(Arch::X86_64),
        current_exe: Some(PathBuf::from(
            "/tmp/.mount_ControLAB/opt/controlab/controlab",
        )),
        appimage_env: Some(PathBuf::from("/home/user/Apps/ControLAB.AppImage")),
        appimage_exists: true,
        rpm_owns_exe: true,
        dpkg_owns_exe: true,
        ..Default::default()
    });
    assert_eq!(env.install_format, InstallFormat::LinuxAppImage);
    assert_eq!(
        env.appimage_path,
        Some(PathBuf::from("/home/user/Apps/ControLAB.AppImage"))
    );

    // Portable binary on Linux must NOT be misclassified as DEB or RPM.
    let portable = detect_from_probe(DetectionProbe {
        platform: Some(Platform::Linux),
        arch: Some(Arch::X86_64),
        current_exe: Some(PathBuf::from(
            "/home/user/controlab/target/release/controlab",
        )),
        ..Default::default()
    });
    assert_eq!(portable.install_format, InstallFormat::LinuxPortable);

    // RPM vs DEB detection
    let rpm = detect_from_probe(DetectionProbe {
        platform: Some(Platform::Linux),
        arch: Some(Arch::X86_64),
        rpm_owns_exe: true,
        ..Default::default()
    });
    assert_eq!(rpm.install_format, InstallFormat::LinuxRpm);

    let deb = detect_from_probe(DetectionProbe {
        platform: Some(Platform::Linux),
        arch: Some(Arch::Aarch64),
        dpkg_owns_exe: true,
        ..Default::default()
    });
    assert_eq!(deb.install_format, InstallFormat::LinuxDeb);

    // Windows NSIS vs Portable
    let nsis = detect_from_probe(DetectionProbe {
        platform: Some(Platform::Windows),
        arch: Some(Arch::X86_64),
        windows_uninstaller_present: true,
        ..Default::default()
    });
    assert_eq!(nsis.install_format, InstallFormat::WindowsNsis);
}

#[test]
fn artifact_selection_matches_platform_arch_and_install_format() {
    let assets = vec![
        ReleaseAssetInfo {
            name: "ControLAB-v1.2.0-linux-amd64.deb".into(),
            download_url: "https://github.com/enthonyaraujo/controLAB/releases/download/v1.2.0/ControLAB-v1.2.0-linux-amd64.deb".into(),
            size: 11_000_000,
            sha256: Some("a".repeat(64)),
        },
        ReleaseAssetInfo {
            name: "ControLAB-v1.2.0-linux-x86_64.rpm".into(),
            download_url: "https://github.com/enthonyaraujo/controLAB/releases/download/v1.2.0/ControLAB-v1.2.0-linux-x86_64.rpm".into(),
            size: 15_000_000,
            sha256: Some("b".repeat(64)),
        },
        ReleaseAssetInfo {
            name: "ControLAB-v1.2.0-linux-x86_64.AppImage".into(),
            download_url: "https://github.com/enthonyaraujo/controLAB/releases/download/v1.2.0/ControLAB-v1.2.0-linux-x86_64.AppImage".into(),
            size: 16_000_000,
            sha256: Some("c".repeat(64)),
        },
        ReleaseAssetInfo {
            name: "ControLAB-v1.2.0-win-x64.exe".into(),
            download_url: "https://github.com/enthonyaraujo/controLAB/releases/download/v1.2.0/ControLAB-v1.2.0-win-x64.exe".into(),
            size: 9_000_000,
            sha256: Some("d".repeat(64)),
        },
        ReleaseAssetInfo {
            name: "ControLAB-v1.2.0-android.apk".into(),
            download_url: "https://github.com/enthonyaraujo/controLAB/releases/download/v1.2.0/ControLAB-v1.2.0-android.apk".into(),
            size: 30_000_000,
            sha256: Some("e".repeat(64)),
        },
    ];
    let sums = BTreeMap::new();

    assert_eq!(
        select_from_github_assets(
            &linux_env(InstallFormat::LinuxDeb, Arch::X86_64, None),
            &assets,
            &sums
        )
        .unwrap()
        .format,
        ArtifactFormat::Deb
    );
    assert_eq!(
        select_from_github_assets(
            &linux_env(InstallFormat::LinuxRpm, Arch::X86_64, None),
            &assets,
            &sums
        )
        .unwrap()
        .format,
        ArtifactFormat::Rpm
    );
    assert_eq!(
        select_from_github_assets(
            &linux_env(
                InstallFormat::LinuxAppImage,
                Arch::X86_64,
                Some(PathBuf::from("/app.AppImage"))
            ),
            &assets,
            &sums
        )
        .unwrap()
        .format,
        ArtifactFormat::AppImage
    );
    // Incompatible architecture (aarch64 Linux when only x86_64 assets exist) MUST return None!
    assert!(
        select_from_github_assets(
            &linux_env(InstallFormat::LinuxDeb, Arch::Aarch64, None),
            &assets,
            &sums
        )
        .is_none()
    );
    // Windows x86_64 selects NSIS
    let win = detect_from_probe(DetectionProbe {
        platform: Some(Platform::Windows),
        arch: Some(Arch::X86_64),
        windows_uninstaller_present: true,
        ..Default::default()
    });
    assert_eq!(
        select_from_github_assets(&win, &assets, &sums)
            .unwrap()
            .format,
        ArtifactFormat::Nsis
    );
    // Android arm64 selects APK, Android x86_64 rejects arm64-only legacy APK
    let android_arm = detect_from_probe(DetectionProbe {
        platform: Some(Platform::Android),
        arch: Some(Arch::Aarch64),
        android_abis: vec!["arm64-v8a".into()],
        ..Default::default()
    });
    assert_eq!(
        select_from_github_assets(&android_arm, &assets, &sums)
            .unwrap()
            .format,
        ArtifactFormat::Apk
    );
    let android_x86 = detect_from_probe(DetectionProbe {
        platform: Some(Platform::Android),
        arch: Some(Arch::X86_64),
        android_abis: vec!["x86_64".into()],
        ..Default::default()
    });
    assert!(select_from_github_assets(&android_x86, &assets, &sums).is_none());

    // Manifest with explicit dual-ABI APK selects cleanly on both arm64-v8a and x86_64!
    let manifest_artifacts = vec![ManifestArtifact {
        platform: Platform::Android,
        arch: Arch::Aarch64,
        format: ArtifactFormat::Apk,
        filename: "ControLAB-v1.2.0-android.apk".into(),
        url: "https://github.com/enthonyaraujo/controLAB/releases/download/v1.2.0/ControLAB-v1.2.0-android.apk".into(),
        size: 30_000_000,
        sha256: "e".repeat(64),
        min_system: MinSystemRequirements {
            android_abis: vec!["arm64-v8a".into(), "x86_64".into()],
            ..Default::default()
        },
        signature: ArtifactSignatureInfo::default(),
    }];
    assert_eq!(
        select_from_manifest(&android_x86, &manifest_artifacts)
            .unwrap()
            .filename,
        "ControLAB-v1.2.0-android.apk"
    );
}

#[test]
fn ed25519_signing_verification_tamper_detection_and_security_policies() {
    let keypair = generate_ed25519_keypair().unwrap();
    let other_keypair = generate_ed25519_keypair().unwrap();
    let payload = br#"{"schema_version":1,"app":"ControLAB","version":"1.2.0"}"#;
    let sig = sign_manifest_bytes(payload, &keypair.private_pkcs8_b64).unwrap();

    let trusted = vec![TrustedPublicKey {
        key_id: keypair.key_id.clone(),
        public_key_b64: keypair.public_key_b64.clone(),
    }];
    assert_eq!(
        verify_manifest_signature(payload, &sig, &trusted),
        SignatureStatus::Verified {
            key_id: keypair.key_id.clone()
        }
    );

    // Tampered manifest bytes -> Invalid
    let tampered = br#"{"schema_version":1,"app":"ControLAB","version":"1.2.1"}"#;
    assert!(matches!(
        verify_manifest_signature(tampered, &sig, &trusted),
        SignatureStatus::Invalid { .. }
    ));

    // Signed with an unknown key -> UntrustedKey
    let other_sig = sign_manifest_bytes(payload, &other_keypair.private_pkcs8_b64).unwrap();
    assert!(matches!(
        verify_manifest_signature(payload, &other_sig, &trusted),
        SignatureStatus::UntrustedKey { .. }
    ));

    // Production authenticity policy blocks unsigned legacy releases from auto-installing!
    let policy = AuthenticityPolicy::with_trusted_keys(trusted);
    let ok_integrity = IntegrityStatus::Verified {
        sha256: "a".repeat(64),
        size: 123,
    };
    assert!(
        policy
            .authorize_install(&ok_integrity, &SignatureStatus::UnsignedLegacy)
            .is_err()
    );
    assert!(
        policy
            .authorize_install(
                &ok_integrity,
                &SignatureStatus::Verified {
                    key_id: keypair.key_id
                }
            )
            .is_ok()
    );
    assert!(
        policy
            .authorize_install(
                &IntegrityStatus::Unavailable,
                &SignatureStatus::Verified { key_id: "k".into() }
            )
            .is_err()
    );

    // URL policy rejects HTTP and unauthorized hosts in production.
    let prod = UrlPolicy::production();
    assert!(
        validate_download_url(
            "https://github.com/enthonyaraujo/controLAB/releases/download/v1.2.0/a.apk",
            &prod
        )
        .is_ok()
    );
    assert!(
        validate_download_url("http://github.com/enthonyaraujo/controLAB/a.apk", &prod).is_err()
    );
    assert!(validate_download_url("https://evil.example.com/a.apk", &prod).is_err());
    assert!(validate_download_url("https://user:pass@github.com/a.apk", &prod).is_err());

    // Filename traversal protection
    assert!(validate_filename("ControLAB-v1.2.0-linux-x86_64.AppImage").is_ok());
    assert!(validate_filename("../escape.deb").is_err());
    assert!(validate_filename("sub/file.deb").is_err());

    // SHA256SUMS round-trip
    let mut entries = BTreeMap::new();
    entries.insert("ControLAB-v1.2.0-android.apk".into(), "a".repeat(64));
    let formatted = format_sha256sums(&entries);
    assert_eq!(parse_sha256sums(&formatted).unwrap(), entries);
}

#[test]
fn github_api_check_with_signed_manifest_etag_caching_and_errors() {
    let payload = b"FAKE-APPIMAGE-BINARY-CONTENT-V1.2.0".to_vec();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = hits.clone();

    // Start dynamic server so we know the assigned port for manifest URLs.
    let shared_routes: Arc<Mutex<HashMap<String, MockResponse>>> =
        Arc::new(Mutex::new(HashMap::new()));
    let routes_ref = shared_routes.clone();

    let server = MockServer::start_dynamic(Arc::new(move |path, headers| {
        if path == "/releases/latest" {
            hits_clone.fetch_add(1, Ordering::Relaxed);
            if headers.get("if-none-match").map(String::as_str) == Some(r#""etag-v120""#) {
                return MockResponse::status(304, "Not Modified", "")
                    .with_header("ETag", r#""etag-v120""#);
            }
        }
        routes_ref
            .lock()
            .unwrap()
            .get(path)
            .cloned()
            .unwrap_or_else(|| MockResponse::status(404, "Not Found", r#"{"message":"Not Found"}"#))
    }));

    let filename = "ControLAB-v1.2.0-linux-x86_64.AppImage";
    let (manifest_bytes, sig_bytes, pubkey, sha) = build_signed_manifest_fixture(
        &server.base_url,
        "1.2.0",
        &payload,
        ArtifactFormat::AppImage,
        Platform::Linux,
        Arch::X86_64,
        filename,
    );
    let sums = format!("{sha}  {filename}\n").into_bytes();

    let release_json = serde_json::to_vec(&json!({
        "tag_name": "v1.2.0",
        "html_url": format!("{}/releases/tag/v1.2.0", server.base_url),
        "published_at": "2026-11-20T12:00:00Z",
        "draft": false,
        "prerelease": false,
        "body": "Release notes from GitHub",
        "assets": [
            {
                "name": "updates.json",
                "size": manifest_bytes.len(),
                "browser_download_url": format!("{}/assets/updates.json", server.base_url)
            },
            {
                "name": "updates.json.sig",
                "size": sig_bytes.len(),
                "browser_download_url": format!("{}/assets/updates.json.sig", server.base_url)
            },
            {
                "name": "SHA256SUMS.txt",
                "size": sums.len(),
                "browser_download_url": format!("{}/assets/SHA256SUMS.txt", server.base_url)
            },
            {
                "name": filename,
                "size": payload.len(),
                "digest": format!("sha256:{sha}"),
                "browser_download_url": format!("{}/downloads/{filename}", server.base_url)
            }
        ]
    }))
    .unwrap();

    {
        let mut map = shared_routes.lock().unwrap();
        map.insert(
            "/releases/latest".into(),
            MockResponse::ok_json(release_json).with_header("ETag", r#""etag-v120""#),
        );
        map.insert(
            "/assets/updates.json".into(),
            MockResponse::ok_json(manifest_bytes),
        );
        map.insert(
            "/assets/updates.json.sig".into(),
            MockResponse::ok_json(sig_bytes),
        );
        map.insert(
            "/assets/SHA256SUMS.txt".into(),
            MockResponse::ok_bytes(sums),
        );
        map.insert(
            format!("/downloads/{filename}"),
            MockResponse::ok_bytes(payload.clone()),
        );
        map.insert(
            "/releases/rate-limit".into(),
            MockResponse::status(403, "Forbidden", r#"{"message":"API rate limit exceeded"}"#)
                .with_header("X-RateLimit-Remaining", "0")
                .with_header("Retry-After", "120"),
        );
        map.insert(
            "/releases/too-many".into(),
            MockResponse::status(429, "Too Many Requests", r#"{"message":"slow down"}"#)
                .with_header("Retry-After", "60"),
        );
        map.insert(
            "/releases/draft".into(),
            MockResponse::ok_json(
                serde_json::to_vec(&json!({
                    "tag_name": "v9.9.9",
                    "draft": true,
                    "prerelease": false,
                    "assets": []
                }))
                .unwrap(),
            ),
        );
        map.insert(
            "/releases/prerelease".into(),
            MockResponse::ok_json(
                serde_json::to_vec(&json!({
                    "tag_name": "v2.0.0-rc.1",
                    "draft": false,
                    "prerelease": true,
                    "assets": []
                }))
                .unwrap(),
            ),
        );
        map.insert(
            "/releases/bad-json".into(),
            MockResponse::ok_bytes(b"not-json".to_vec()),
        );
        map.insert(
            "/releases/evil-redirect".into(),
            MockResponse::status(302, "Found", "")
                .with_header("Location", "https://evil.example.org/malware.json"),
        );
    }

    let env = linux_env(
        InstallFormat::LinuxAppImage,
        Arch::X86_64,
        Some(PathBuf::from("/home/user/ControLAB.AppImage")),
    );
    let mut cfg = CheckConfig {
        current_version: "1.1.0".into(),
        channel: Channel::Stable,
        environment: env,
        endpoint_url: format!("{}/releases/latest", server.base_url),
        direct_manifest_feed: false,
        url_policy: UrlPolicy::isolated_test(&[]),
        authenticity: AuthenticityPolicy::with_trusted_keys(vec![pubkey.clone()]),
        timeout: Duration::from_secs(5),
        repository_url: server.base_url.clone(),
    };

    // 1. Fresh check succeeds with verified Ed25519 signature and exact artifact.
    let first = check_for_updates(&cfg, None).unwrap();
    let CheckResult::Available(avail) = &first.result else {
        panic!("expected Available update");
    };
    assert_eq!(avail.version, "1.2.0");
    assert!(avail.signature.is_verified());
    assert_eq!(avail.artifact.as_ref().unwrap().filename, filename);
    assert_eq!(first.cache.etag.as_deref(), Some(r#""etag-v120""#));

    // 2. Second check uses ETag -> 304 Not Modified and returns cached result!
    let second = check_for_updates(&cfg, Some(&first.cache)).unwrap();
    assert_eq!(second.result, first.result);
    assert_eq!(hits.load(Ordering::Relaxed), 2);

    // Preferences restore the timestamp and ETag, not a trusted release body.
    // The first check after a restart must therefore request the full response.
    let restored = UpdateCheckCache {
        last_result: None,
        ..first.cache.clone()
    };
    assert_eq!(
        check_for_updates(&cfg, Some(&restored)).unwrap().result,
        first.result
    );

    // 3. Same or newer installed version -> UpToDate (never downgrades!).
    cfg.current_version = "1.2.0".into();
    assert!(matches!(
        check_for_updates(&cfg, None).unwrap().result,
        CheckResult::UpToDate { .. }
    ));
    cfg.current_version = "1.3.0".into();
    assert!(matches!(
        check_for_updates(&cfg, None).unwrap().result,
        CheckResult::UpToDate { .. }
    ));

    // 4. Draft and prerelease ignored on stable channel
    cfg.current_version = "1.1.0".into();
    cfg.endpoint_url = format!("{}/releases/draft", server.base_url);
    assert!(matches!(
        check_for_updates(&cfg, None).unwrap().result,
        CheckResult::UpToDate { .. }
    ));
    cfg.endpoint_url = format!("{}/releases/prerelease", server.base_url);
    assert!(matches!(
        check_for_updates(&cfg, None).unwrap().result,
        CheckResult::UpToDate { .. }
    ));

    // 5. HTTP error handling: 403 rate limit, 429, 404, malformed JSON, unauthorized redirect, offline
    cfg.endpoint_url = format!("{}/releases/rate-limit", server.base_url);
    assert!(matches!(
        check_for_updates(&cfg, None),
        Err(UpdateError::RateLimited {
            retry_after_secs: Some(120)
        })
    ));

    cfg.endpoint_url = format!("{}/releases/too-many", server.base_url);
    assert!(matches!(
        check_for_updates(&cfg, None),
        Err(UpdateError::RateLimited {
            retry_after_secs: Some(60)
        })
    ));

    cfg.endpoint_url = format!("{}/releases/missing", server.base_url);
    assert!(matches!(
        check_for_updates(&cfg, None),
        Err(UpdateError::HttpNotFound(_))
    ));

    cfg.endpoint_url = format!("{}/releases/bad-json", server.base_url);
    assert!(matches!(
        check_for_updates(&cfg, None),
        Err(UpdateError::InvalidMetadata(_))
    ));

    cfg.endpoint_url = format!("{}/releases/evil-redirect", server.base_url);
    assert!(matches!(
        check_for_updates(&cfg, None),
        Err(UpdateError::UnauthorizedUrl(_))
    ));

    // Closed local port simulates offline / connection refused
    cfg.endpoint_url = "http://127.0.0.1:1/releases/latest".into();
    assert!(matches!(
        check_for_updates(&cfg, None),
        Err(UpdateError::Offline(_))
    ));
}

#[test]
fn download_verification_corruption_interruption_and_cancellation() {
    let valid_payload = vec![0x5Au8; 128 * 1024];
    let valid_sha = sha256_bytes(&valid_payload);

    let mut routes = HashMap::new();
    routes.insert(
        "/ok.AppImage".into(),
        MockResponse::ok_bytes(valid_payload.clone()),
    );
    let mut corrupted = valid_payload.clone();
    corrupted[100] ^= 0xFF;
    routes.insert(
        "/corrupted.AppImage".into(),
        MockResponse::ok_bytes(corrupted),
    );

    let mut truncated = MockResponse::ok_bytes(valid_payload.clone());
    truncated.truncate_at = Some(32 * 1024);
    routes.insert("/truncated.AppImage".into(), truncated);

    let mut slow = MockResponse::ok_bytes(vec![0x33u8; 256 * 1024]);
    slow.chunk_delay_ms = 25;
    routes.insert("/slow.AppImage".into(), slow);

    let server = MockServer::start(routes);
    let temp = TempDir::new("download");
    let policy = UrlPolicy::isolated_test(&[]);

    // 1. Valid download verifies SHA-256 and reports progress.
    let artifact = SelectedArtifact {
        platform: Platform::Linux,
        arch: Arch::X86_64,
        format: ArtifactFormat::AppImage,
        filename: "ControLAB-v1.2.0-linux-x86_64.AppImage".into(),
        url: format!("{}/ok.AppImage", server.base_url),
        size: valid_payload.len() as u64,
        sha256: Some(valid_sha.clone()),
        android_version_code: None,
        android_cert_sha256: None,
        android_application_id: None,
        authenticode_signed: false,
        from_manifest: true,
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let mut progress_events = 0usize;
    let downloaded = download_and_verify(
        &artifact,
        "1.2.0",
        &temp.0,
        &policy,
        Duration::from_secs(5),
        &cancel,
        |_| progress_events += 1,
    )
    .unwrap();
    assert!(downloaded.path.is_file());
    assert!(downloaded.integrity.is_verified());
    assert!(progress_events >= 1);
    assert_eq!(downloaded.sha256, valid_sha);

    // 2. Corrupted payload rejected and temp file cleaned up.
    let mut bad_art = artifact.clone();
    bad_art.filename = "corrupted.AppImage".into();
    bad_art.url = format!("{}/corrupted.AppImage", server.base_url);
    assert!(matches!(
        download_and_verify(
            &bad_art,
            "1.2.0",
            &temp.0,
            &policy,
            Duration::from_secs(5),
            &cancel,
            |_| {}
        ),
        Err(UpdateError::IntegrityMismatch(_))
    ));
    assert!(!temp.0.join("verified/1.2.0/corrupted.AppImage").exists());

    // 3. Interrupted/truncated download rejected and temp file cleaned up.
    let mut trunc_art = artifact.clone();
    trunc_art.filename = "truncated.AppImage".into();
    trunc_art.url = format!("{}/truncated.AppImage", server.base_url);
    assert!(matches!(
        download_and_verify(
            &trunc_art,
            "1.2.0",
            &temp.0,
            &policy,
            Duration::from_secs(5),
            &cancel,
            |_| {}
        ),
        Err(UpdateError::IntegrityMismatch(_) | UpdateError::Offline(_))
    ));
    assert!(!temp.0.join("verified/1.2.0/truncated.AppImage").exists());

    // 4. Mid-stream cancellation aborts cleanly and deletes `.part` file.
    let slow_cancel = Arc::new(AtomicBool::new(false));
    let trigger = slow_cancel.clone();
    let mut slow_art = artifact.clone();
    slow_art.filename = "slow.AppImage".into();
    slow_art.url = format!("{}/slow.AppImage", server.base_url);
    slow_art.size = 256 * 1024;
    slow_art.sha256 = Some(sha256_bytes(&vec![0x33u8; 256 * 1024]));
    let res = download_and_verify(
        &slow_art,
        "1.2.0",
        &temp.0,
        &policy,
        Duration::from_secs(5),
        &slow_cancel,
        |p| {
            if p.downloaded_bytes > 0 {
                trigger.store(true, Ordering::Relaxed);
            }
        },
    );
    assert!(matches!(res, Err(UpdateError::Cancelled)));
    // Staging directory must have no leftover `.part` files!
    let leftover_parts = fs::read_dir(temp.0.join("staging"))
        .unwrap()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "part"))
        .count();
    assert_eq!(leftover_parts, 0);

    // Stale partial cleanup removes orphan `.part` files.
    fs::write(temp.0.join("staging/orphan.part"), b"junk").unwrap();
    cleanup_stale_partials(&temp.0);
    assert!(!temp.0.join("staging/orphan.part").exists());
}

#[test]
fn appimage_swap_replaces_safely_and_rolls_back_on_failure() {
    let temp = TempDir::new("appimage-swap");
    let target = temp.0.join("ControLAB.AppImage");
    let new_img = temp.0.join("ControLAB-new.AppImage");

    let old_bytes = b"#!/bin/sh\necho old-v1.1.0\n";
    let new_bytes = b"#!/bin/sh\necho new-v1.2.0\n";
    fs::write(&target, old_bytes).unwrap();
    fs::write(&new_img, new_bytes).unwrap();
    let new_sha = sha256_bytes(new_bytes);

    // 1. CLI parser round-trip
    let args: Vec<String> = vec![
        "controlab".into(),
        "--apply-appimage-update".into(),
        "--pid".into(),
        "999999".into(),
        "--target".into(),
        target.to_string_lossy().into(),
        "--new".into(),
        new_img.to_string_lossy().into(),
        "--sha256".into(),
        new_sha.clone(),
        "--relaunch".into(),
    ];
    let parsed = parse_appimage_swap_args(&args).unwrap().unwrap();
    assert_eq!(parsed.old_pid, Some(999999));
    assert_eq!(parsed.target_path, target);
    assert_eq!(parsed.new_path, new_img);
    assert_eq!(parsed.expected_sha256, new_sha);
    assert!(parsed.relaunch);

    // 2. Wrong SHA-256 refuses to touch target (old AppImage preserved intact!).
    let bad_req = AppImageSwapRequest {
        old_pid: None,
        target_path: target.clone(),
        new_path: new_img.clone(),
        expected_sha256: "0".repeat(64),
        relaunch: false,
        wait_timeout: Duration::from_millis(50),
    };
    assert!(execute_appimage_swap(&bad_req).is_err());
    assert_eq!(fs::read(&target).unwrap(), old_bytes);

    // 3. Valid swap atomically replaces target, preserves +x and removes backup.
    #[cfg(target_os = "linux")]
    {
        let busy = AppImageSwapRequest {
            old_pid: Some(std::process::id()),
            expected_sha256: new_sha.clone(),
            wait_timeout: Duration::ZERO,
            ..bad_req.clone()
        };
        assert!(execute_appimage_swap(&busy).is_err());
        assert_eq!(fs::read(&target).unwrap(), old_bytes);
    }
    let ok_req = AppImageSwapRequest {
        old_pid: None,
        target_path: target.clone(),
        new_path: new_img.clone(),
        expected_sha256: new_sha.clone(),
        relaunch: false,
        wait_timeout: Duration::from_millis(50),
    };
    execute_appimage_swap(&ok_req).unwrap();
    assert_eq!(fs::read(&target).unwrap(), new_bytes);
    verify_file_integrity(&target, &new_sha, Some(new_bytes.len() as u64)).unwrap();

    // 4. Rollback when relaunch fails (non-executable / unrunnable binary format with relaunch=true)
    let broken_img = temp.0.join("ControLAB-broken.AppImage");
    let broken_bytes = b"\x00\x01\x02\x03not-an-executable-format";
    fs::write(&broken_img, broken_bytes).unwrap();
    let broken_sha = sha256_bytes(broken_bytes);
    let rollback_req = AppImageSwapRequest {
        old_pid: None,
        target_path: target.clone(),
        new_path: broken_img,
        expected_sha256: broken_sha,
        relaunch: true,
        wait_timeout: Duration::from_millis(50),
    };
    assert!(execute_appimage_swap(&rollback_req).is_err());
    // Must have automatically rolled back to previous working AppImage!
    assert_eq!(fs::read(&target).unwrap(), new_bytes);
}

#[test]
fn windows_nsis_args_preserve_install_dir_last_and_waitpid() {
    let args = build_nsis_args(
        4321,
        Some(Path::new(r"\\?\C:\Users\Dev Test\Programs\ControLAB")),
    );
    assert_eq!(
        args,
        vec![
            "/S",
            "/WAITPID=4321",
            "/RELAUNCH",
            r"/D=C:\Users\Dev Test\Programs\ControLAB",
        ]
    );
    for dir in [None, Some(Path::new(r"C:\")), Some(Path::new("relative"))] {
        assert_eq!(build_nsis_args(4321, dir), ["/WAITPID=4321"]);
    }
}

// Only run in the disposable Windows job. NSIS waits for this test process to exit,
// so the parent CI step verifies that the new executable actually started.
#[cfg(windows)]
#[test]
#[ignore = "requires a disposable NSIS installation and the relaunch probe"]
fn windows_update_launches_nsis_and_requests_exit() {
    let target = fs::canonicalize(std::env::var_os("CONTROLAB_NSIS_TARGET").unwrap()).unwrap();
    let installer = PathBuf::from(std::env::var_os("CONTROLAB_NSIS_PROBE").unwrap());
    assert!(target.join("uninstall.exe").is_file());
    let env = detect_from_probe(DetectionProbe {
        platform: Some(Platform::Windows),
        current_exe: Some(target.join("controlab.exe")),
        windows_uninstaller_present: true,
        ..Default::default()
    });
    let result = controlab_updater::installer::windows::install_windows(&env, &installer).unwrap();
    assert!(matches!(
        result,
        InstallOutcome::ExitForExternalUpdate { .. }
    ));
}

struct MockAndroidBridge {
    can_install: bool,
    inspection: Result<ApkInspection, String>,
    session_start: Result<AndroidSessionStart, String>,
    polled_status: Mutex<Option<AndroidInstallStatus>>,
}

impl AndroidInstallBridge for MockAndroidBridge {
    fn can_request_package_installs(&self) -> bool {
        self.can_install
    }

    fn open_unknown_sources_settings(&self) -> Result<(), String> {
        Ok(())
    }

    fn inspect_apk(&self, _apk_path: &Path) -> Result<ApkInspection, String> {
        self.inspection.clone()
    }

    fn start_session_install(&self, _apk_path: &Path) -> Result<AndroidSessionStart, String> {
        self.session_start.clone()
    }

    fn poll_install_status(&self) -> Option<AndroidInstallStatus> {
        self.polled_status.lock().unwrap().take()
    }
}

#[test]
fn android_installer_validates_permissions_signature_abi_version_and_session() {
    let temp = TempDir::new("android-bridge");
    let apk_path = temp.0.join("ControLAB-v1.2.0-android.apk");
    fs::write(&apk_path, b"PK\x03\x04fake-apk").unwrap();
    let apk_sha = sha256_bytes(b"PK\x03\x04fake-apk");

    let env = EnvironmentInfo {
        platform: Platform::Android,
        arch: Arch::Aarch64,
        install_format: InstallFormat::AndroidApk,
        current_exe: None,
        appimage_path: None,
        install_dir: None,
        os_detail: "Android 14".into(),
        android_abis: vec!["arm64-v8a".into()],
        android_sdk_int: Some(34),
        android_version_code: Some(1_001_000),
        android_signing_cert_sha256: Some("11".repeat(32)),
    };
    let artifact = SelectedArtifact {
        platform: Platform::Android,
        arch: Arch::Aarch64,
        format: ArtifactFormat::Apk,
        filename: "ControLAB-v1.2.0-android.apk".into(),
        url: "https://github.com/enthonyaraujo/controLAB/releases/download/v1.2.0/ControLAB-v1.2.0-android.apk".into(),
        size: 12,
        sha256: Some(apk_sha.clone()),
        android_version_code: Some(1_002_000),
        android_cert_sha256: Some("11".repeat(32)),
        android_application_id: Some(ANDROID_APPLICATION_ID.into()),
        authenticode_signed: false,
        from_manifest: true,
    };

    // 1. Missing unknown-sources permission
    let no_perm = MockAndroidBridge {
        can_install: false,
        inspection: Err("unreachable".into()),
        session_start: Err("unreachable".into()),
        polled_status: Mutex::new(None),
    };
    assert!(matches!(
        install_android(&env, &artifact, &apk_path, Some(&no_perm)),
        Err(UpdateError::PermissionRequired(_))
    ));

    // 2. Signature mismatch rejected safely without uninstalling
    let wrong_sig = MockAndroidBridge {
        can_install: true,
        inspection: Ok(ApkInspection {
            package_name: ANDROID_APPLICATION_ID.into(),
            version_name: "1.2.0".into(),
            version_code: 1_002_000,
            signing_cert_sha256: Some("22".repeat(32)),
            signature_matches_installed: false,
            compatible_abi: true,
        }),
        session_start: Ok(AndroidSessionStart::Committed { session_id: 1 }),
        polled_status: Mutex::new(None),
    };
    assert!(matches!(
        install_android(&env, &artifact, &apk_path, Some(&wrong_sig)),
        Err(UpdateError::SignatureConflict(_))
    ));

    // 3. Downgrade versionCode blocked
    let downgrade = MockAndroidBridge {
        can_install: true,
        inspection: Ok(ApkInspection {
            package_name: ANDROID_APPLICATION_ID.into(),
            version_name: "1.0.0".into(),
            version_code: 10_000,
            signing_cert_sha256: Some("11".repeat(32)),
            signature_matches_installed: true,
            compatible_abi: true,
        }),
        session_start: Ok(AndroidSessionStart::Committed { session_id: 1 }),
        polled_status: Mutex::new(None),
    };
    assert!(matches!(
        install_android(&env, &artifact, &apk_path, Some(&downgrade)),
        Err(UpdateError::DowngradeBlocked { .. })
    ));

    // 4. Incompatible ABI blocked
    let wrong_abi = MockAndroidBridge {
        can_install: true,
        inspection: Ok(ApkInspection {
            package_name: ANDROID_APPLICATION_ID.into(),
            version_name: "1.2.0".into(),
            version_code: 1_002_000,
            signing_cert_sha256: Some("11".repeat(32)),
            signature_matches_installed: true,
            compatible_abi: false,
        }),
        session_start: Ok(AndroidSessionStart::Committed { session_id: 1 }),
        polled_status: Mutex::new(None),
    };
    assert!(matches!(
        install_android(&env, &artifact, &apk_path, Some(&wrong_abi)),
        Err(UpdateError::NoCompatibleArtifact(_))
    ));

    // 5. Valid APK hands off to Android PackageInstaller session cleanly
    let valid_bridge = Arc::new(MockAndroidBridge {
        can_install: true,
        inspection: Ok(ApkInspection {
            package_name: ANDROID_APPLICATION_ID.into(),
            version_name: "1.2.0".into(),
            version_code: 1_002_000,
            signing_cert_sha256: Some("11".repeat(32)),
            signature_matches_installed: true,
            compatible_abi: true,
        }),
        session_start: Ok(AndroidSessionStart::Committed { session_id: 77 }),
        polled_status: Mutex::new(None),
    });
    let outcome = install_verified(InstallRequest {
        environment: &env,
        artifact: &artifact,
        file_path: &apk_path,
        expected_sha256: &apk_sha,
        integrity: &IntegrityStatus::Verified {
            sha256: apk_sha.clone(),
            size: 12,
        },
        signature: &SignatureStatus::Verified {
            key_id: "key1".into(),
        },
        policy: &AuthenticityPolicy::with_trusted_keys(vec![]),
        android_bridge: Some(valid_bridge),
    })
    .unwrap();
    assert!(matches!(
        outcome,
        InstallOutcome::HandedOffToAndroidSystem { .. }
    ));

    // 6. Broadcast status mapping
    assert!(matches!(
        status_to_error(&AndroidInstallStatus::Cancelled),
        Some(UpdateError::Cancelled)
    ));
    assert!(matches!(
        status_to_error(&AndroidInstallStatus::Storage("low".into())),
        Some(UpdateError::InsufficientStorage(_))
    ));
    assert!(matches!(
        status_to_error(&AndroidInstallStatus::Conflict("sig".into())),
        Some(UpdateError::SignatureConflict(_))
    ));
    assert!(status_to_error(&AndroidInstallStatus::Success).is_none());
}

#[test]
fn state_machine_transitions_and_background_service_flow() {
    // Verify explicit state transition rules
    assert!(UpdaterState::Idle.can_transition_to(&UpdaterState::Checking));
    assert!(
        UpdaterState::Checking.can_transition_to(&UpdaterState::UpToDate {
            current_version: "1.1.0".into(),
            checked_at_unix: 0,
        })
    );
    assert!(
        !UpdaterState::Idle.can_transition_to(&UpdaterState::Completed {
            version: "1.2.0".into(),
            restart_required: false,
            message: "ok".into(),
        })
    );

    // End-to-end async UpdateService check -> download -> verify -> ReadyToInstall
    // A tiny signed executable records the handoff, then records its own relaunch.
    let payload = br#"#!/bin/sh
if [ "$1" = "--apply-appimage-update" ]; then
  printf '%s\n' "$@" > "$5.args"
else
  echo started > "$0.started"
fi
"#
    .to_vec();
    let filename = "ControLAB-v1.2.0-linux-x86_64.AppImage";
    let routes: Arc<Mutex<HashMap<String, MockResponse>>> = Arc::new(Mutex::new(HashMap::new()));
    let routes_clone = routes.clone();
    let server = MockServer::start_dynamic(Arc::new(move |path, _| {
        routes_clone
            .lock()
            .unwrap()
            .get(path)
            .cloned()
            .unwrap_or_else(|| MockResponse::status(404, "Not Found", ""))
    }));
    let (manifest_bytes, sig_bytes, pubkey, _sha) = build_signed_manifest_fixture(
        &server.base_url,
        "1.2.0",
        &payload,
        ArtifactFormat::AppImage,
        Platform::Linux,
        Arch::X86_64,
        filename,
    );
    {
        let mut map = routes.lock().unwrap();
        map.insert(
            "/updates.json".into(),
            MockResponse::ok_json(manifest_bytes),
        );
        map.insert("/updates.json.sig".into(), MockResponse::ok_json(sig_bytes));
        map.insert(
            format!("/downloads/{filename}"),
            MockResponse::ok_bytes(payload),
        );
    }

    let temp = TempDir::new("service");
    let target = temp.0.join("ControLAB Test.AppImage");
    fs::write(&target, "old").unwrap();
    let env = linux_env(
        InstallFormat::LinuxAppImage,
        Arch::X86_64,
        Some(target.clone()),
    );
    let service = UpdateService::start(ServiceConfig {
        check: CheckConfig {
            current_version: "1.1.0".into(),
            channel: Channel::Stable,
            environment: env,
            endpoint_url: format!("{}/updates.json", server.base_url),
            direct_manifest_feed: true,
            url_policy: UrlPolicy::isolated_test(&[]),
            authenticity: AuthenticityPolicy::with_trusted_keys(vec![pubkey]),
            timeout: Duration::from_secs(5),
            repository_url: server.base_url.clone(),
        },
        cache_dir: temp.0.clone(),
        android_bridge: None,
        on_wake: None,
    });

    service.check(Some(UpdateCheckCache::default()));
    let mut seen_states = Vec::new();
    let mut available_update = None;
    for _ in 0..100 {
        for ev in service.poll() {
            if let UpdateEvent::StateChanged(st) = ev {
                seen_states.push(st.label());
                if let UpdaterState::Available(upd) = st {
                    available_update = Some(*upd);
                }
            }
        }
        if available_update.is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let upd = available_update.expect("service must discover update");
    assert!(seen_states.contains(&"Checking"));
    assert!(seen_states.contains(&"Available"));

    // Download without auto-install -> Downloading -> Verifying -> ReadyToInstall
    service.download(upd.clone(), false);
    let mut ready_path = None;
    for _ in 0..100 {
        for ev in service.poll() {
            if let UpdateEvent::StateChanged(st) = ev {
                seen_states.push(st.label());
                if let UpdaterState::ReadyToInstall {
                    file_path,
                    integrity,
                    signature,
                    ..
                } = st
                {
                    assert!(integrity.is_verified());
                    assert!(signature.is_verified());
                    ready_path = Some(file_path);
                }
            }
        }
        if ready_path.is_some() {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(ready_path.expect("ReadyToInstall reached").is_file());
    assert!(seen_states.contains(&"Downloading"));
    assert!(seen_states.contains(&"Verifying"));
    assert!(seen_states.contains(&"ReadyToInstall"));
    assert!(!seen_states.contains(&"Failed"));
    let mut unsigned = upd.clone();
    unsigned.signature = SignatureStatus::UnsignedLegacy;
    service.download(unsigned, true);
    let mut blocked = false;
    for _ in 0..100 {
        for event in service.poll() {
            match event {
                UpdateEvent::StateChanged(UpdaterState::Failed {
                    stage: FailureStage::Verify,
                    error: UpdateError::UnsignedNotAllowed(_),
                    ..
                }) => blocked = true,
                other => panic!("Unexpected event for unsigned install: {other:?}"),
            }
        }
        if blocked {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(blocked);
    assert_eq!(fs::read(&target).unwrap(), b"old");

    #[cfg(target_os = "linux")]
    {
        // Reuse the verified download. Verify that no second confirmation is needed.
        service.download(upd, true);
        let args_path = target.with_extension("AppImage.args");
        let mut exit = false;
        for _ in 0..200 {
            for event in service.poll() {
                match event {
                    UpdateEvent::RequestAppExit { .. } => exit = true,
                    UpdateEvent::StateChanged(
                        UpdaterState::Downloading { .. }
                        | UpdaterState::Verifying { .. }
                        | UpdaterState::Installing { .. },
                    ) => (),
                    other => panic!("Unexpected event during install: {other:?}"),
                }
            }
            if exit && args_path.exists() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(exit);
        let args = fs::read_to_string(args_path)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let mut swap = parse_appimage_swap_args(&args).unwrap().unwrap();
        assert_eq!(swap.old_pid.take(), Some(std::process::id()));
        assert_eq!(swap.target_path, target);
        assert!(swap.relaunch);
        execute_appimage_swap(&swap).unwrap();
        let marker = target.with_extension("AppImage.started");
        for _ in 0..100 {
            if marker.exists() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(marker.exists());
        assert_eq!(
            fs::read(&target).unwrap(),
            fs::read(&swap.new_path).unwrap()
        );
    }
}
