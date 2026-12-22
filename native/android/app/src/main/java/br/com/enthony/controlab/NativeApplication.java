package br.com.enthony.controlab;

import android.app.Activity;
import android.app.Application;
import android.app.PendingIntent;
import android.content.Intent;
import android.content.pm.PackageInfo;
import android.content.pm.PackageInstaller;
import android.content.pm.PackageManager;
import android.content.pm.Signature;
import android.content.pm.SigningInfo;
import android.net.Uri;
import android.os.Build;
import android.os.StatFs;
import android.provider.Settings;
import android.view.View;
import android.view.Window;
import android.view.WindowInsetsController;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.security.MessageDigest;
import java.text.SimpleDateFormat;
import java.util.Date;
import java.util.Locale;
import java.util.zip.ZipFile;

/**
 * Process-scoped Android application; scientific calculations and updater core run in Rust.
 * This class provides only minimal Android SDK bridges (system bar contrast, PackageInstaller
 * sessions, APK preflight inspection and private-data backup export).
 */
public final class NativeApplication extends Application {
    /**
     * Dark or light icons on the status and navigation bars, from Rust's native thread. The
     * window stays edge-to-edge; only icon contrast changes, and only on the UI thread.
     */
    @SuppressWarnings("deprecation") // View flags are the only API before Android 11.
    public void setSystemBarIcons(Activity activity, boolean darkStatus, boolean darkNavigation) {
        activity.runOnUiThread(() -> {
            Window window = activity.getWindow();
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                WindowInsetsController controller = window.getInsetsController();
                if (controller == null) {
                    return;
                }
                int status = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS;
                int navigation = WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
                controller.setSystemBarsAppearance(
                        (darkStatus ? status : 0) | (darkNavigation ? navigation : 0),
                        status | navigation);
            } else {
                View decor = window.getDecorView();
                int status = View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR;
                int navigation = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                        ? View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR : 0;
                int flags = decor.getSystemUiVisibility() & ~(status | navigation);
                decor.setSystemUiVisibility(flags
                        | (darkStatus ? status : 0) | (darkNavigation ? navigation : 0));
            }
        });
    }

    public int getSdkInt() {
        return Build.VERSION.SDK_INT;
    }

    public String getSupportedAbisCsv() {
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < Build.SUPPORTED_ABIS.length; i++) {
            if (i > 0) {
                sb.append(',');
            }
            sb.append(Build.SUPPORTED_ABIS[i]);
        }
        return sb.toString();
    }

    @SuppressWarnings("deprecation")
    public long getInstalledVersionCode() {
        try {
            PackageInfo info = getPackageManager().getPackageInfo(getPackageName(), 0);
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                return info.getLongVersionCode();
            }
            return info.versionCode;
        } catch (Throwable ignored) {
            return 0L;
        }
    }

    public String getSigningCertSha256() {
        try {
            PackageInfo info = getPackageInfoWithSignatures(getPackageName());
            return extractCertSha256(info);
        } catch (Throwable ignored) {
            return "";
        }
    }

    public boolean canRequestPackageInstalls() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            return getPackageManager().canRequestPackageInstalls();
        }
        return true;
    }

    public void openUnknownSourcesSettings(Activity activity) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            return;
        }
        Runnable open = () -> {
            Intent intent = new Intent(
                    Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                    Uri.parse("package:" + getPackageName()));
            intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
            startActivity(intent);
        };
        if (activity != null) {
            activity.runOnUiThread(open);
        } else {
            open.run();
        }
    }

    /**
     * Inspects a downloaded APK before opening a PackageInstaller session.
     * Format: {@code OK|packageName|versionName|versionCode|certSha256|sigMatches|abiCompatible}
     * or {@code ERR|message}.
     */
    @SuppressWarnings("deprecation")
    public String inspectDownloadedApk(String apkPath) {
        try {
            File file = new File(apkPath);
            if (!file.isFile()) {
                return "ERR|Arquivo APK não encontrado.";
            }
            int flags = Build.VERSION.SDK_INT >= Build.VERSION_CODES.P
                    ? PackageManager.GET_SIGNING_CERTIFICATES
                    : PackageManager.GET_SIGNATURES;
            PackageInfo archive = getPackageManager().getPackageArchiveInfo(apkPath, flags);
            if (archive == null) {
                return "ERR|APK inválido ou incompatível com esta versão do Android.";
            }
            String pkg = archive.packageName == null ? "" : archive.packageName;
            String verName = archive.versionName == null ? "" : archive.versionName;
            long verCode = Build.VERSION.SDK_INT >= Build.VERSION_CODES.P
                    ? archive.getLongVersionCode()
                    : archive.versionCode;
            String archiveCert = extractCertSha256(archive);
            String installedCert = getSigningCertSha256();
            boolean sigMatches = !archiveCert.isEmpty()
                    && !installedCert.isEmpty()
                    && archiveCert.equalsIgnoreCase(installedCert);
            boolean abiOk = hasCompatibleNativeLibrary(file);
            return "OK|"
                    + sanitizeField(pkg) + "|"
                    + sanitizeField(verName) + "|"
                    + verCode + "|"
                    + sanitizeField(archiveCert) + "|"
                    + (sigMatches ? "1" : "0") + "|"
                    + (abiOk ? "1" : "0");
        } catch (Throwable error) {
            return "ERR|" + sanitizeField(error.getMessage());
        }
    }

    /**
     * Streams the verified APK into an Android {@link PackageInstaller.Session} and commits it.
     * Returns {@code OK|sessionId}, {@code PERMISSION|}, {@code STORAGE|detail}, or {@code ERR|detail}.
     */
    public String startSessionInstall(String apkPath) {
        if (!canRequestPackageInstalls()) {
            return "PERMISSION|";
        }
        File file = new File(apkPath);
        if (!file.isFile()) {
            return "ERR|Arquivo APK verificado não encontrado.";
        }
        long length = file.length();
        try {
            StatFs stat = new StatFs(getCacheDir().getAbsolutePath());
            long available = stat.getAvailableBytes();
            if (available < length * 2L) {
                return "STORAGE|Espaço livre insuficiente (" + (available / (1024 * 1024)) + " MB disponíveis).";
            }
        } catch (Throwable ignored) {
            // Proceed if StatFs is unavailable; PackageInstaller enforces storage too.
        }

        PackageInstaller installer = getPackageManager().getPackageInstaller();
        PackageInstaller.Session session = null;
        int sessionId = -1;
        try {
            UpdateInstallReceiver.resetStatus();
            PackageInstaller.SessionParams params = new PackageInstaller.SessionParams(
                    PackageInstaller.SessionParams.MODE_FULL_INSTALL);
            params.setAppPackageName(getPackageName());
            params.setSize(length);
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                params.setRequireUserAction(PackageInstaller.SessionParams.USER_ACTION_REQUIRED);
            }
            sessionId = installer.createSession(params);
            session = installer.openSession(sessionId);

            try (InputStream in = new FileInputStream(file);
                 OutputStream out = session.openWrite("controlab-update.apk", 0, length)) {
                byte[] buffer = new byte[64 * 1024];
                int read;
                while ((read = in.read(buffer)) != -1) {
                    out.write(buffer, 0, read);
                }
                session.fsync(out);
            }

            Intent callbackIntent = new Intent(this, UpdateInstallReceiver.class);
            int flags = PendingIntent.FLAG_UPDATE_CURRENT;
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.S) {
                flags |= PendingIntent.FLAG_MUTABLE;
            }
            PendingIntent pendingIntent = PendingIntent.getBroadcast(
                    this, sessionId, callbackIntent, flags);
            session.commit(pendingIntent.getIntentSender());
            session.close();
            session = null;
            return "OK|" + sessionId;
        } catch (SecurityException sec) {
            return "PERMISSION|" + sanitizeField(sec.getMessage());
        } catch (Throwable error) {
            if (session != null) {
                try {
                    session.abandon();
                } catch (Throwable ignored) {
                }
                try {
                    session.close();
                } catch (Throwable ignored) {
                }
            } else if (sessionId >= 0) {
                try {
                    installer.abandonSession(sessionId);
                } catch (Throwable ignored) {
                }
            }
            return "ERR|" + sanitizeField(error.getMessage());
        }
    }

    public String pollInstallStatus() {
        return UpdateInstallReceiver.takeStatus();
    }

    /**
     * Exports a copy of private preferences, scripts and diagrams to app external files directory
     * so users can safely preserve their work before an uninstall-required signature migration.
     */
    public String exportUserDataBackup() {
        try {
            File ext = getExternalFilesDir(null);
            if (ext == null) {
                return "ERR|Armazenamento externo do aplicativo indisponível.";
            }
            String stamp = new SimpleDateFormat("yyyyMMdd-HHmmss", Locale.US).format(new Date());
            File dest = new File(new File(ext, "backups"), "controlab-backup-" + stamp);
            if (!dest.mkdirs() && !dest.isDirectory()) {
                return "ERR|Não foi possível criar diretório de backup.";
            }
            File filesDir = getFilesDir();
            File configDir = new File(filesDir, "config");
            if (configDir.isDirectory()) {
                copyRecursive(configDir, new File(dest, "config"));
            }
            File workspaceDir = new File(filesDir, "ControLAB");
            if (workspaceDir.isDirectory()) {
                copyRecursive(workspaceDir, new File(dest, "ControLAB"));
            }
            return "OK|" + dest.getAbsolutePath();
        } catch (Throwable error) {
            return "ERR|" + sanitizeField(error.getMessage());
        }
    }

    private static void copyRecursive(File src, File dst) throws IOException {
        if (src.isDirectory()) {
            if (!dst.exists() && !dst.mkdirs()) {
                throw new IOException("Falha ao criar diretório " + dst.getAbsolutePath());
            }
            File[] children = src.listFiles();
            if (children != null) {
                for (File child : children) {
                    copyRecursive(child, new File(dst, child.getName()));
                }
            }
        } else if (src.isFile()) {
            try (InputStream in = new FileInputStream(src);
                 OutputStream out = new FileOutputStream(dst)) {
                byte[] buf = new byte[16 * 1024];
                int n;
                while ((n = in.read(buf)) != -1) {
                    out.write(buf, 0, n);
                }
            }
        }
    }

    @SuppressWarnings("deprecation")
    private PackageInfo getPackageInfoWithSignatures(String pkgName) throws PackageManager.NameNotFoundException {
        int flags = Build.VERSION.SDK_INT >= Build.VERSION_CODES.P
                ? PackageManager.GET_SIGNING_CERTIFICATES
                : PackageManager.GET_SIGNATURES;
        return getPackageManager().getPackageInfo(pkgName, flags);
    }

    @SuppressWarnings("deprecation")
    private static String extractCertSha256(PackageInfo info) {
        if (info == null) {
            return "";
        }
        Signature[] sigs = null;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            SigningInfo signingInfo = info.signingInfo;
            if (signingInfo != null) {
                sigs = signingInfo.hasMultipleSigners()
                        ? signingInfo.getApkContentsSigners()
                        : signingInfo.getSigningCertificateHistory();
            }
        }
        if ((sigs == null || sigs.length == 0) && info.signatures != null) {
            sigs = info.signatures;
        }
        if (sigs == null || sigs.length == 0 || sigs[0] == null) {
            return "";
        }
        try {
            MessageDigest md = MessageDigest.getInstance("SHA-256");
            byte[] digest = md.digest(sigs[0].toByteArray());
            StringBuilder hex = new StringBuilder(digest.length * 2);
            for (byte b : digest) {
                hex.append(String.format(Locale.US, "%02x", b));
            }
            return hex.toString();
        } catch (Throwable ignored) {
            return "";
        }
    }

    private static boolean hasCompatibleNativeLibrary(File apkFile) {
        try (ZipFile zip = new ZipFile(apkFile)) {
            for (String abi : Build.SUPPORTED_ABIS) {
                if (zip.getEntry("lib/" + abi + "/libcontrolab_native.so") != null) {
                    return true;
                }
            }
            return false;
        } catch (Throwable ignored) {
            return false;
        }
    }

    private static String sanitizeField(String value) {
        return value == null ? "" : value.replace('\n', ' ').replace('|', '/');
    }
}
