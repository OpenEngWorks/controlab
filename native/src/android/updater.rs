//! JNI bridge between `controlab-updater` and Android's `NativeApplication` / `PackageInstaller`.

use controlab_updater::installer::android::{
    AndroidInstallBridge, AndroidInstallStatus, AndroidSessionStart, ApkInspection,
};
use controlab_updater::{Arch, EnvironmentInfo, InstallFormat, Platform};
use jni::{
    JValue, jni_sig, jni_str,
    objects::{JObject, JString},
};
use std::path::Path;
use std::sync::Arc;

/// JNI-backed implementation of `AndroidInstallBridge`.
pub struct JniAndroidUpdaterBridge;

impl JniAndroidUpdaterBridge {
    pub fn shared() -> Arc<dyn AndroidInstallBridge> {
        Arc::new(Self)
    }
}

fn call_string_no_args(method: &jni::strings::JNIStr) -> Result<String, String> {
    let bridge = super::BRIDGE
        .get()
        .ok_or_else(|| "Bridge Android não inicializada.".to_owned())?;
    bridge
        .vm
        .attach_current_thread(|env| -> jni::errors::Result<String> {
            let obj = env
                .call_method(
                    &bridge.application,
                    method,
                    jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            if obj.is_null() {
                return Ok(String::new());
            }
            env.cast_local::<JString>(obj)?.try_to_string(env)
        })
        .map_err(|err| format!("JNI {method}: {err}"))
}

fn call_string_with_str(method: &jni::strings::JNIStr, arg: &str) -> Result<String, String> {
    let bridge = super::BRIDGE
        .get()
        .ok_or_else(|| "Bridge Android não inicializada.".to_owned())?;
    bridge
        .vm
        .attach_current_thread(|env| -> jni::errors::Result<String> {
            let j_arg = env.new_string(arg)?;
            let obj = env
                .call_method(
                    &bridge.application,
                    method,
                    jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
                    &[JValue::Object(&j_arg)],
                )?
                .l()?;
            if obj.is_null() {
                return Ok(String::new());
            }
            env.cast_local::<JString>(obj)?.try_to_string(env)
        })
        .map_err(|err| format!("JNI {method}: {err}"))
}

/// Builds a rich `EnvironmentInfo` enriched with Android SDK version, supported ABIs,
/// installed `versionCode` and running APK signing certificate SHA-256.
pub fn detect_android_environment() -> EnvironmentInfo {
    let Some(bridge) = super::BRIDGE.get() else {
        return controlab_updater::detect_environment();
    };
    let (sdk_int, version_code, abis_csv, cert_sha256) = bridge
        .vm
        .attach_current_thread(|env| -> jni::errors::Result<_> {
            let sdk = env
                .call_method(
                    &bridge.application,
                    jni_str!("getSdkInt"),
                    jni_sig!("()I"),
                    &[],
                )?
                .i()?;
            let code = env
                .call_method(
                    &bridge.application,
                    jni_str!("getInstalledVersionCode"),
                    jni_sig!("()J"),
                    &[],
                )?
                .j()?;
            let abis_obj = env
                .call_method(
                    &bridge.application,
                    jni_str!("getSupportedAbisCsv"),
                    jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            let abis = if abis_obj.is_null() {
                String::new()
            } else {
                env.cast_local::<JString>(abis_obj)?.try_to_string(env)?
            };
            let cert_obj = env
                .call_method(
                    &bridge.application,
                    jni_str!("getSigningCertSha256"),
                    jni_sig!("()Ljava/lang/String;"),
                    &[],
                )?
                .l()?;
            let cert = if cert_obj.is_null() {
                String::new()
            } else {
                env.cast_local::<JString>(cert_obj)?.try_to_string(env)?
            };
            Ok((sdk, code, abis, cert))
        })
        .unwrap_or_else(|_| (0, 0, String::new(), String::new()));

    let android_abis: Vec<String> = abis_csv
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let arch = android_abis
        .first()
        .map(|a| Arch::from_android_abi(a))
        .filter(|a| *a != Arch::Other)
        .unwrap_or_else(Arch::current);

    EnvironmentInfo {
        platform: Platform::Android,
        arch,
        install_format: InstallFormat::AndroidApk,
        current_exe: None,
        appimage_path: None,
        install_dir: None,
        os_detail: if sdk_int > 0 {
            format!("Android (API {sdk_int})")
        } else {
            "Android".into()
        },
        android_abis: if android_abis.is_empty() {
            vec![arch.android_abi().to_owned()]
        } else {
            android_abis
        },
        android_sdk_int: (sdk_int > 0).then_some(sdk_int as u32),
        android_version_code: (version_code > 0).then_some(version_code as u64),
        android_signing_cert_sha256: (!cert_sha256.is_empty()).then_some(cert_sha256),
    }
}

/// Exports private scripts and preferences to the app external backup folder.
pub fn export_user_data_backup() -> Result<String, String> {
    let raw = call_string_no_args(jni_str!("exportUserDataBackup"))?;
    if let Some(path) = raw.strip_prefix("OK|") {
        Ok(path.to_owned())
    } else if let Some(err) = raw.strip_prefix("ERR|") {
        Err(err.to_owned())
    } else {
        Err(format!("Resposta inesperada do backup Android: {raw}"))
    }
}

impl AndroidInstallBridge for JniAndroidUpdaterBridge {
    fn can_request_package_installs(&self) -> bool {
        let Some(bridge) = super::BRIDGE.get() else {
            return false;
        };
        bridge
            .vm
            .attach_current_thread(|env| -> jni::errors::Result<bool> {
                env.call_method(
                    &bridge.application,
                    jni_str!("canRequestPackageInstalls"),
                    jni_sig!("()Z"),
                    &[],
                )?
                .z()
            })
            .unwrap_or(false)
    }

    fn open_unknown_sources_settings(&self) -> Result<(), String> {
        let bridge = super::BRIDGE
            .get()
            .ok_or_else(|| "Bridge Android não inicializada.".to_owned())?;
        let invoked = super::insets::with_activity(
            "Abrir configurações de fontes desconhecidas",
            |env, activity, _| {
                env.call_method(
                    &bridge.application,
                    jni_str!("openUnknownSourcesSettings"),
                    jni_sig!("(Landroid/app/Activity;)V"),
                    &[JValue::Object(activity)],
                )?;
                Ok(())
            },
        );
        if invoked.is_some() {
            return Ok(());
        }
        bridge
            .vm
            .attach_current_thread(|env| -> jni::errors::Result<()> {
                let null_activity = JObject::null();
                env.call_method(
                    &bridge.application,
                    jni_str!("openUnknownSourcesSettings"),
                    jni_sig!("(Landroid/app/Activity;)V"),
                    &[JValue::Object(&null_activity)],
                )?;
                Ok(())
            })
            .map_err(|err| format!("Não foi possível abrir configurações Android: {err}"))
    }

    fn inspect_apk(&self, apk_path: &Path) -> Result<ApkInspection, String> {
        let path_str = apk_path.to_string_lossy();
        let raw = call_string_with_str(jni_str!("inspectDownloadedApk"), &path_str)?;
        if let Some(err) = raw.strip_prefix("ERR|") {
            return Err(err.to_owned());
        }
        let Some(rest) = raw.strip_prefix("OK|") else {
            return Err(format!(
                "Resposta inesperada de inspectDownloadedApk: {raw}"
            ));
        };
        let parts: Vec<&str> = rest.split('|').collect();
        if parts.len() < 6 {
            return Err(format!("Metadados incompletos do APK: {raw}"));
        }
        let version_code = parts[2]
            .parse::<u64>()
            .map_err(|_| format!("versionCode inválido: {}", parts[2]))?;
        Ok(ApkInspection {
            package_name: parts[0].to_owned(),
            version_name: parts[1].to_owned(),
            version_code,
            signing_cert_sha256: (!parts[3].is_empty()).then(|| parts[3].to_owned()),
            signature_matches_installed: parts[4] == "1",
            compatible_abi: parts[5] == "1",
        })
    }

    fn start_session_install(&self, apk_path: &Path) -> Result<AndroidSessionStart, String> {
        let path_str = apk_path.to_string_lossy();
        let raw = call_string_with_str(jni_str!("startSessionInstall"), &path_str)?;
        if let Some(id_str) = raw.strip_prefix("OK|") {
            let session_id = id_str.parse::<i32>().unwrap_or(0);
            Ok(AndroidSessionStart::Committed { session_id })
        } else if raw.starts_with("PERMISSION|") {
            Ok(AndroidSessionStart::PermissionRequired)
        } else if let Some(detail) = raw.strip_prefix("STORAGE|") {
            Ok(AndroidSessionStart::InsufficientStorage(detail.to_owned()))
        } else if let Some(err) = raw.strip_prefix("ERR|") {
            Err(err.to_owned())
        } else {
            Err(format!("Resposta inesperada de startSessionInstall: {raw}"))
        }
    }

    fn poll_install_status(&self) -> Option<AndroidInstallStatus> {
        let raw = call_string_no_args(jni_str!("pollInstallStatus")).ok()?;
        if raw.is_empty() {
            return None;
        }
        let (code, detail) = raw.split_once('|').unwrap_or((raw.as_str(), ""));
        let msg = detail.to_owned();
        Some(match code {
            "PENDING_USER_ACTION" => AndroidInstallStatus::PendingUserAction,
            "SUCCESS" => AndroidInstallStatus::Success,
            "CANCELLED" => AndroidInstallStatus::Cancelled,
            "CONFLICT" => AndroidInstallStatus::Conflict(msg),
            "INCOMPATIBLE" => AndroidInstallStatus::Incompatible(msg),
            "STORAGE" => AndroidInstallStatus::Storage(msg),
            "INVALID" => AndroidInstallStatus::Invalid(msg),
            "BLOCKED" => AndroidInstallStatus::Blocked(msg),
            _ => AndroidInstallStatus::Failure(msg),
        })
    }
}
