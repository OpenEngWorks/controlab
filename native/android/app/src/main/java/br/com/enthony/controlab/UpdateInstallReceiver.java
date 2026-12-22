package br.com.enthony.controlab;

import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageInstaller;
import android.os.Build;
import android.util.Log;

/**
 * Receives Android PackageInstaller session commit callbacks and launches
 * the system confirmation UI when {@link PackageInstaller#STATUS_PENDING_USER_ACTION} arrives.
 */
public final class UpdateInstallReceiver extends BroadcastReceiver {
    private static final String TAG = "ControLABUpdater";
    private static final Object LOCK = new Object();
    private static String latestStatus = null;

    static void resetStatus() {
        synchronized (LOCK) {
            latestStatus = null;
        }
    }

    static String takeStatus() {
        synchronized (LOCK) {
            String value = latestStatus;
            latestStatus = null;
            return value == null ? "" : value;
        }
    }

    private static void setStatus(String status) {
        synchronized (LOCK) {
            latestStatus = status;
        }
    }

    @Override
    public void onReceive(Context context, Intent intent) {
        if (intent == null) {
            return;
        }
        int status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE);
        String message = intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE);
        String safeMessage = message == null ? "" : message.replace('\n', ' ').replace('|', '/');

        switch (status) {
            case PackageInstaller.STATUS_PENDING_USER_ACTION: {
                Intent confirmIntent = getParcelableIntent(intent);
                if (confirmIntent != null) {
                    confirmIntent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                    try {
                        context.startActivity(confirmIntent);
                        setStatus("PENDING_USER_ACTION|");
                    } catch (Throwable error) {
                        Log.e(TAG, "Failed to launch PackageInstaller confirmation UI", error);
                        setStatus("FAILURE|" + sanitize(error.getMessage()));
                    }
                } else {
                    setStatus("FAILURE|Intent de confirmação ausente no PackageInstaller.");
                }
                break;
            }
            case PackageInstaller.STATUS_SUCCESS:
                setStatus("SUCCESS|");
                break;
            case PackageInstaller.STATUS_FAILURE_ABORTED:
                setStatus("CANCELLED|" + safeMessage);
                break;
            case PackageInstaller.STATUS_FAILURE_CONFLICT:
                setStatus("CONFLICT|" + safeMessage);
                break;
            case PackageInstaller.STATUS_FAILURE_INCOMPATIBLE:
                setStatus("INCOMPATIBLE|" + safeMessage);
                break;
            case PackageInstaller.STATUS_FAILURE_STORAGE:
                setStatus("STORAGE|" + safeMessage);
                break;
            case PackageInstaller.STATUS_FAILURE_INVALID:
                setStatus("INVALID|" + safeMessage);
                break;
            case PackageInstaller.STATUS_FAILURE_BLOCKED:
                setStatus("BLOCKED|" + safeMessage);
                break;
            default:
                setStatus("FAILURE|" + safeMessage);
                break;
        }
    }

    @SuppressWarnings("deprecation")
    private static Intent getParcelableIntent(Intent intent) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            return intent.getParcelableExtra(Intent.EXTRA_INTENT, Intent.class);
        }
        return intent.getParcelableExtra(Intent.EXTRA_INTENT);
    }

    private static String sanitize(String raw) {
        return raw == null ? "" : raw.replace('\n', ' ').replace('|', '/');
    }
}
