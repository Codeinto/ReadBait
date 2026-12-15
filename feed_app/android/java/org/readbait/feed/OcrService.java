package org.readbait.feed;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.os.Build;
import android.os.Handler;
import android.os.IBinder;
import android.os.Looper;
import android.os.PowerManager;
import android.util.Log;

/**
 * Dedicated background Foreground Service running in `:ocr` process.
 * Keeps `rb-convert ocr` alive even when Main (NativeActivity) is backgrounded or swiped
 * away from Recents, and shows live progress in the Android notification shade.
 */
public class OcrService extends Service {
    private static final String TAG = "readbait-ocr";

    public static final String ACTION_SYNC = "org.readbait.feed.OCR_SYNC";
    public static final String ACTION_TOGGLE_PAUSE = "org.readbait.feed.OCR_TOGGLE_PAUSE";
    private static final String EXTRA_FOREGROUND = "foreground";

    private static final String CHANNEL_PROGRESS = "ocr_progress";
    private static final String CHANNEL_DONE = "ocr_done";
    private static final int NOTIF_PROGRESS_ID = 4101;
    private static final int NOTIF_DONE_ID = 4102;

    private static final int STATE_IDLE = 0;
    private static final int STATE_RUNNING = 1;
    private static final int STATE_PAUSED = 2;

    private static final long WAKE_LOCK_TIMEOUT_MS = 30L * 60L * 1000L;

    static {
        System.loadLibrary("readbait");
    }

    private native void nativeRunLoop(String filesDir);
    private static native void nativeSync(String filesDir);
    private static native boolean nativeTogglePause(String filesDir);
    private static native void nativeShutdown();

    private final Object lock = new Object();
    private boolean workerRunning = false;
    private boolean pendingRestart = false;
    private boolean inForeground = false;
    private int lastStartId = 0;
    private int completedCount = 0;
    private String lastCompletedTitle = null;

    private Handler mainHandler;
    private NotificationManager nm;
    private PowerManager.WakeLock wakeLock;
    private String filesDir;

    /** Called from Main (UI process) whenever `ocr_queue.json` changes. */
    public static void sync(Context ctx, boolean shouldRun) {
        Intent i = new Intent(ctx, OcrService.class);
        i.setAction(ACTION_SYNC);
        i.putExtra(EXTRA_FOREGROUND, shouldRun);
        try {
            if (shouldRun) {
                ctx.startForegroundService(i);
            } else {
                ctx.startService(i);
            }
        } catch (Throwable t) {
            Log.w(TAG, "sync(" + shouldRun + ") failed: " + t);
        }
    }

    @Override
    public void onCreate() {
        super.onCreate();
        mainHandler = new Handler(Looper.getMainLooper());
        nm = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        filesDir = getFilesDir().getAbsolutePath();
        createChannels();
        PowerManager pm = (PowerManager) getSystemService(POWER_SERVICE);
        if (pm != null) {
            wakeLock = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "readbait:ocr");
            wakeLock.setReferenceCounted(false);
        }
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        lastStartId = startId;
        String action = intent != null ? intent.getAction() : null;
        boolean startedAsForeground = intent == null
                || ACTION_TOGGLE_PAUSE.equals(action)
                || intent.getBooleanExtra(EXTRA_FOREGROUND, false);

        if (startedAsForeground && !inForeground) {
            enterForeground(buildProgressNotification(tr("Очередь OCR", "OCR queue"), tr("Подготовка…", "Preparing…"), 0, 0, true, false));
        }

        if (ACTION_TOGGLE_PAUSE.equals(action)) {
            nativeTogglePause(filesDir);
            startOrRestartLoop();
            return START_STICKY;
        }

        nativeSync(filesDir);
        startOrRestartLoop();
        return START_STICKY;
    }

    @Override
    public void onTaskRemoved(Intent rootIntent) {
        // Keep running in background when the user swipes Readbait away from Recents.
        Log.i(TAG, "task removed; OCR service stays alive");
    }

    @Override
    public void onDestroy() {
        nativeShutdown();
        releaseWakeLock();
        super.onDestroy();
    }

    private void startOrRestartLoop() {
        synchronized (lock) {
            if (workerRunning) {
                pendingRestart = true;
                return;
            }
            workerRunning = true;
            pendingRestart = false;
        }
        Thread t = new Thread(new Runnable() {
            @Override
            public void run() {
                while (true) {
                    try {
                        nativeRunLoop(filesDir);
                    } catch (Throwable err) {
                        Log.e(TAG, "nativeRunLoop error", err);
                    }
                    synchronized (lock) {
                        if (pendingRestart) {
                            pendingRestart = false;
                            continue;
                        }
                        workerRunning = false;
                        break;
                    }
                }
                mainHandler.post(new Runnable() {
                    @Override
                    public void run() {
                        synchronized (lock) {
                            if (workerRunning) return;
                        }
                        if (!inForeground) {
                            stopSelfResult(lastStartId);
                        }
                    }
                });
            }
        }, "readbait-ocr-worker");
        t.start();
    }

    /** Called from Rust (`nativeRunLoop`) on every state/page transition. */
    @SuppressWarnings("unused")
    public void onOcrState(final int state, final String title, final int done, final int total,
                           final int queueLen, final String error) {
        mainHandler.post(new Runnable() {
            @Override
            public void run() {
                handleState(state, title, done, total, queueLen, error);
            }
        });
    }

    /** Called from Rust (`nativeRunLoop`) when a book finishes OCR. */
    @SuppressWarnings("unused")
    public void onOcrCompleted(final String title, final boolean duplicate) {
        if (duplicate) return;
        mainHandler.post(new Runnable() {
            @Override
            public void run() {
                completedCount++;
                lastCompletedTitle = title;
            }
        });
    }

    private void handleState(int state, String title, int done, int total, int queueLen, String error) {
        if (state == STATE_RUNNING) {
            acquireWakeLock();
            String safeTitle = (title == null || title.isEmpty()) ? tr("Очередь OCR", "OCR queue") : title;
            String sub;
            if (total > 0) {
                int pct = Math.min(100, Math.max(0, Math.round(done * 100.0f / total)));
                sub = done + " / " + total + tr(" стр. (", " pp. (") + pct + "%)";
                if (queueLen > 1) sub += tr(" · ещё ", " · more: ") + (queueLen - 1);
            } else {
                sub = tr("Подготовка…", "Preparing…");
                if (queueLen > 1) sub += tr(" · в очереди ", " · queued: ") + queueLen;
            }
            Notification n = buildProgressNotification(tr("Распознавание: ", "Recognizing: ") + safeTitle, sub, done, total, true, false);
            if (!inForeground) {
                enterForeground(n);
            } else if (nm != null) {
                nm.notify(NOTIF_PROGRESS_ID, n);
            }
        } else if (state == STATE_PAUSED) {
            releaseWakeLock();
            String safeTitle = (title == null || title.isEmpty()) ? tr("Очередь OCR", "OCR queue") : title;
            boolean hasErr = error != null && !error.isEmpty();
            String sub;
            if (hasErr) {
                sub = tr("Ошибка: ", "Error: ") + error;
            } else if (total > 0) {
                int pct = Math.min(100, Math.max(0, Math.round(done * 100.0f / total)));
                sub = tr("Пауза · ", "Paused · ") + done + " / " + total + tr(" стр. (", " pp. (") + pct + "%)";
            } else {
                sub = tr("Пауза · нажмите «Продолжить»", "Paused · tap “Resume”");
            }
            Notification n = buildProgressNotification(tr("OCR на паузе: ", "OCR paused: ") + safeTitle, sub, done, total, false, hasErr);
            if (nm != null) {
                nm.notify(NOTIF_PROGRESS_ID, n);
            }
            if (inForeground) {
                stopForeground(STOP_FOREGROUND_DETACH);
                inForeground = false;
            }
        } else {
            // STATE_IDLE: queue is completely empty
            releaseWakeLock();
            if (inForeground) {
                stopForeground(STOP_FOREGROUND_REMOVE);
                inForeground = false;
            }
            if (nm != null) {
                nm.cancel(NOTIF_PROGRESS_ID);
                if (completedCount > 0) {
                    String text = completedCount == 1 && lastCompletedTitle != null
                            ? lastCompletedTitle
                            : tr("Добавлено книг: ", "Books added: ") + completedCount;
                    nm.notify(NOTIF_DONE_ID, buildDoneNotification(text));
                }
            }
            completedCount = 0;
            lastCompletedTitle = null;
        }
    }

    private void enterForeground(Notification n) {
        try {
            if (Build.VERSION.SDK_INT >= 29) {
                startForeground(NOTIF_PROGRESS_ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC);
            } else {
                startForeground(NOTIF_PROGRESS_ID, n);
            }
            inForeground = true;
        } catch (Throwable t) {
            Log.e(TAG, "startForeground failed", t);
        }
    }

    private void acquireWakeLock() {
        try {
            if (wakeLock != null) {
                wakeLock.acquire(WAKE_LOCK_TIMEOUT_MS);
            }
        } catch (Throwable t) {
            Log.w(TAG, "wakeLock acquire failed: " + t);
        }
    }

    private void releaseWakeLock() {
        try {
            if (wakeLock != null && wakeLock.isHeld()) {
                wakeLock.release();
            }
        } catch (Throwable t) {
            Log.w(TAG, "wakeLock release failed: " + t);
        }
    }

    /** ru or en, by the interface's language (Main.en). */
    private String tr(String ru, String en) {
        return Main.tr(this, ru, en);
    }

    private void createChannels() {
        if (nm == null) return;
        NotificationChannel prog = new NotificationChannel(
                CHANNEL_PROGRESS,
                tr("Фоновое распознавание OCR", "Background OCR"),
                NotificationManager.IMPORTANCE_LOW
        );
        prog.setDescription(tr("Прогресс распознавания сканов PDF и DjVu в фоне", "Progress of recognizing scanned PDF and DjVu in the background"));
        prog.setShowBadge(false);
        nm.createNotificationChannel(prog);

        NotificationChannel done = new NotificationChannel(
                CHANNEL_DONE,
                tr("Готовые книги OCR", "OCR books ready"),
                NotificationManager.IMPORTANCE_LOW
        );
        done.setDescription(tr("Уведомление о завершении фонового распознавания", "Notice when background recognition finishes"));
        nm.createNotificationChannel(done);
    }

    private int smallIcon() {
        int id = getResources().getIdentifier("ic_ocr_notif", "drawable", getPackageName());
        return id != 0 ? id : android.R.drawable.stat_notify_sync;
    }

    private PendingIntent openAppIntent() {
        Intent i = new Intent(this, Main.class);
        i.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_SINGLE_TOP | Intent.FLAG_ACTIVITY_CLEAR_TOP);
        return PendingIntent.getActivity(this, 1, i, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
    }

    private PendingIntent togglePauseIntent() {
        Intent i = new Intent(this, OcrService.class);
        i.setAction(ACTION_TOGGLE_PAUSE);
        return PendingIntent.getForegroundService(this, 2, i, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
    }

    private Notification buildProgressNotification(String title, String text, int done, int total,
                                                   boolean running, boolean hasError) {
        Notification.Builder b = new Notification.Builder(this, CHANNEL_PROGRESS)
                .setSmallIcon(smallIcon())
                .setContentTitle(title)
                .setContentText(text)
                .setOnlyAlertOnce(true)
                .setOngoing(running)
                .setCategory(Notification.CATEGORY_PROGRESS)
                .setContentIntent(openAppIntent());

        if (running) {
            if (total > 0) {
                b.setProgress(total, done, false);
            } else {
                b.setProgress(0, 0, true);
            }
        } else if (total > 0) {
            b.setProgress(total, done, false);
        }

        String btnLabel = running ? tr("Пауза", "Pause") : (hasError ? tr("Повторить", "Retry") : tr("Продолжить", "Resume"));
        Notification.Action action = new Notification.Action.Builder(
                null, btnLabel, togglePauseIntent()
        ).build();
        b.addAction(action);

        return b.build();
    }

    private Notification buildDoneNotification(String text) {
        return new Notification.Builder(this, CHANNEL_DONE)
                .setSmallIcon(smallIcon())
                .setContentTitle(tr("Распознавание OCR завершено", "OCR finished"))
                .setContentText(text)
                .setAutoCancel(true)
                .setContentIntent(openAppIntent())
                .build();
    }
}
