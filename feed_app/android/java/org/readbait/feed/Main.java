package org.readbait.feed;

import android.app.NativeActivity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.os.VibrationEffect;
import android.os.Vibrator;
import android.util.Log;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.os.VibratorManager;
import android.provider.OpenableColumns;
import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.ArrayList;

/**
 * The app is Rust (NativeActivity runs libreadbait.so); this class only adds what
 * needs Java: the system file picker and the clipboard.
 */
public class Main extends NativeActivity {
    static final int PICK = 7;
    static final int REQ_NOTIF = 8;
    private boolean notifPermissionAsked = false;

    /** The interface's language as Rust last set it (setLang); null until then. */
    static volatile Boolean EN = null;

    /** Called from Rust (i18n.rs): the interface's language changed. */
    public void setLang(boolean en) {
        EN = en;
    }

    /** Is the interface in English? Rust's word in this process; elsewhere (the OCR
     *  service runs in a process of its own) settings.json's "lang", else the phone's locale. */
    static boolean en(android.content.Context c) {
        Boolean e = EN;
        if (e != null) return e;
        try {
            File f = new File(c.getFilesDir(), "feed_app/data/settings.json");
            if (f.isFile()) {
                String s = new String(java.nio.file.Files.readAllBytes(f.toPath()), "UTF-8");
                if (s.contains("\"lang\":\"en\"")) return true;
                if (s.contains("\"lang\":\"ru\"")) return false;
            }
        } catch (Throwable t) {
            Log.w("readbait", "lang: " + t);
        }
        String l = java.util.Locale.getDefault().getLanguage();
        return !(l.startsWith("ru") || l.startsWith("uk") || l.startsWith("be") || l.startsWith("kk"));
    }

    /** ru or en, by the interface's language. */
    static String tr(android.content.Context c, String ru, String en) {
        return en(c) ? en : ru;
    }

    @Override
    protected void onCreate(android.os.Bundle saved) {
        super.onCreate(saved);
        preferFastestMode();
        initSound();
    }

    /** Asks the display for its fastest refresh rate (90/120 Hz) at the current
     *  resolution. Without it many phones (Samsung, Xiaomi, Pixel) keep an app at
     *  60 Hz: the frame rate hint from native code alone is often ignored, the
     *  window's preferred display mode is not. */
    void preferFastestMode() {
        try {
            android.view.Display d = getWindowManager().getDefaultDisplay();
            android.view.Display.Mode cur = d.getMode(), best = cur;
            for (android.view.Display.Mode m : d.getSupportedModes()) {
                if (m.getPhysicalWidth() == cur.getPhysicalWidth() && m.getPhysicalHeight() == cur.getPhysicalHeight()
                        && m.getRefreshRate() > best.getRefreshRate()) best = m;
            }
            android.view.WindowManager.LayoutParams lp = getWindow().getAttributes();
            lp.preferredDisplayModeId = best.getModeId();
            getWindow().setAttributes(lp);
            android.util.Log.i("readbait", "display: " + cur.getRefreshRate() + " Hz now, asked for " + best.getRefreshRate() + " Hz");
        } catch (Throwable t) {
            android.util.Log.w("readbait", "display mode: " + t);
        }
    }

    /** Called from Rust: the system picker, several files at once. The chosen files
     *  are copied to files/picked/<pick>/<n>/<name>, then files/picked/list.txt names them
     *  (empty when the reader cancelled). Rust waits for list.txt. */
    public void pickFiles() {
        runOnUiThread(new Runnable() {
            public void run() {
                Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT);
                i.addCategory(Intent.CATEGORY_OPENABLE);
                i.setType("*/*");
                i.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true);
                i.putExtra("android.content.extra.SHOW_ADVANCED", true);
                i.putExtra(android.provider.DocumentsContract.EXTRA_INITIAL_URI,
                        Uri.parse("content://com.android.externalstorage.documents/document/primary:Download"));
                startActivityForResult(i, PICK);
            }
        });
    }

    /** Called from Rust: a card's note in Android's own dialog (the system keyboard
     *  types any language into it, which a NativeActivity window cannot take).
     *  The answer goes to files/note.txt: "ok\n" + the text, or "cancel". */
    public void editNote(final String initial) {
        openTextDialog("note.txt", tr(this, "Заметка к карточке", "Note on the card"), tr(this, "коротко, своими словами", "briefly, in your own words"), tr(this, "Сохранить", "Save"), initial, true);
    }

    /** Called from Rust (modules/topic.rs, «Слово дня»): single-line Android dialog with
     *  the system keyboard. Writes files/topic.txt: "ok\n" + word, or "cancel". */
    public void editTopic(final String initial) {
        openTextDialog("topic.txt", tr(this, "Слово дня", "Word of the day"), tr(this, "деньги, стоицизм…", "money, stoicism…"), tr(this, "Найти", "Find"), initial, false);
    }

    private void openTextDialog(final String outFile, final String title, final String hint,
                                final String okLabel, final String initial, final boolean multiline) {
        runOnUiThread(new Runnable() {
            public void run() {
                final android.widget.EditText et = new android.widget.EditText(Main.this);
                et.setText(initial);
                et.setSelection(et.getText().length());
                et.setHint(hint);
                if (multiline) {
                    et.setMinLines(3);
                    et.setInputType(android.text.InputType.TYPE_CLASS_TEXT
                            | android.text.InputType.TYPE_TEXT_FLAG_MULTI_LINE
                            | android.text.InputType.TYPE_TEXT_FLAG_CAP_SENTENCES);
                } else {
                    et.setSingleLine(true);
                    et.setImeOptions(android.view.inputmethod.EditorInfo.IME_ACTION_SEARCH);
                    et.setInputType(android.text.InputType.TYPE_CLASS_TEXT);
                }
                int pad = (int) (20 * getResources().getDisplayMetrics().density);
                android.widget.FrameLayout box = new android.widget.FrameLayout(Main.this);
                box.setPadding(pad, pad / 2, pad, 0);
                box.addView(et);
                final android.app.AlertDialog d = new android.app.AlertDialog.Builder(Main.this,
                        android.R.style.Theme_DeviceDefault_Dialog_Alert)
                    .setTitle(title)
                    .setView(box)
                    .setPositiveButton(okLabel, new android.content.DialogInterface.OnClickListener() {
                        public void onClick(android.content.DialogInterface di, int w) {
                            answerFile(outFile, "ok\n" + et.getText().toString());
                        }
                    })
                    .setNegativeButton(tr(Main.this, "Отмена", "Cancel"), new android.content.DialogInterface.OnClickListener() {
                        public void onClick(android.content.DialogInterface di, int w) {
                            answerFile(outFile, "cancel");
                        }
                    })
                    .setOnCancelListener(new android.content.DialogInterface.OnCancelListener() {
                        public void onCancel(android.content.DialogInterface di) {
                            answerFile(outFile, "cancel");
                        }
                    })
                    .create();
                if (!multiline) {
                    et.setOnEditorActionListener(new android.widget.TextView.OnEditorActionListener() {
                        public boolean onEditorAction(android.widget.TextView v, int actionId, android.view.KeyEvent ev) {
                            if (actionId == android.view.inputmethod.EditorInfo.IME_ACTION_SEARCH
                                    || actionId == android.view.inputmethod.EditorInfo.IME_ACTION_DONE) {
                                answerFile(outFile, "ok\n" + et.getText().toString());
                                d.dismiss();
                                return true;
                            }
                            return false;
                        }
                    });
                }
                d.getWindow().setSoftInputMode(android.view.WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE);
                d.show();
                et.requestFocus();
            }
        });
    }

    void answerFile(String name, String s) {
        try {
            File tmp = new File(getFilesDir(), name + ".tmp");
            FileOutputStream o = new FileOutputStream(tmp);
            o.write(s.getBytes("UTF-8"));
            o.close();
            tmp.renameTo(new File(getFilesDir(), name));
        } catch (Exception e) {
        }
    }

    /** Called from Rust (chrome.rs, «Чистый экран»): hides the status and navigation
     *  bars (a swipe from the edge shows them for a while), or shows them again. */
    public void setImmersive(final boolean on) {
        runOnUiThread(new Runnable() {
            public void run() {
                if (getWindow() == null) return;
                View decor = getWindow().getDecorView();
                if (Build.VERSION.SDK_INT >= 30) {
                    WindowInsetsController c = getWindow().getInsetsController();
                    if (c == null) return;
                    if (on) {
                        c.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
                        c.hide(WindowInsets.Type.systemBars());
                    } else {
                        c.show(WindowInsets.Type.systemBars());
                    }
                } else {
                    decor.setSystemUiVisibility(on
                        ? View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY | View.SYSTEM_UI_FLAG_FULLSCREEN | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                            | View.SYSTEM_UI_FLAG_LAYOUT_STABLE | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                        : 0);
                }
            }
        });
    }

    private Vibrator vibrator;

    private Vibrator vibrator() {
        if (vibrator == null) {
            if (Build.VERSION.SDK_INT >= 31) {
                VibratorManager vm = (VibratorManager) getSystemService(VIBRATOR_MANAGER_SERVICE);
                if (vm != null) vibrator = vm.getDefaultVibrator();
            }
            if (vibrator == null) vibrator = (Vibrator) getSystemService(VIBRATOR_SERVICE);
        }
        return vibrator;
    }

    /** The sounds of a collected card's reveal (android.rs sound): assets/sfx/*.wav,
     *  stored uncompressed in the APK. Short star/scan clips use preloaded SoundPool;
     *  the 5-second final.wav uses MediaPlayer so it never hits SoundPool's buffer limit. */
    private static final String[] SFX = {"star_0", "star_1", "star_2", "star_3", "star_4", "scan", "final"};
    private android.media.SoundPool sfx;
    private int[] sfxIds;
    private boolean[] sfxReady;
    private android.media.MediaPlayer finalPlayer;

    private synchronized void initSound() {
        if (sfx != null) return;
        try {
            android.media.AudioAttributes aa = new android.media.AudioAttributes.Builder()
                .setUsage(android.media.AudioAttributes.USAGE_MEDIA)
                .setContentType(android.media.AudioAttributes.CONTENT_TYPE_MUSIC).build();
            sfx = new android.media.SoundPool.Builder().setMaxStreams(8).setAudioAttributes(aa).build();
            sfxIds = new int[SFX.length];
            sfxReady = new boolean[SFX.length];
            sfx.setOnLoadCompleteListener(new android.media.SoundPool.OnLoadCompleteListener() {
                @Override
                public void onLoadComplete(android.media.SoundPool sp, int sampleId, int status) {
                    if (status == 0 && sfxIds != null) {
                        for (int i = 0; i < sfxIds.length; i++) {
                            if (sfxIds[i] == sampleId) sfxReady[i] = true;
                        }
                    } else {
                        Log.w("readbait-sfx", "load failed id=" + sampleId + " status=" + status);
                    }
                }
            });
            // Load short clips (0..5) into SoundPool; final.wav (6) is 5s stereo and plays via MediaPlayer
            for (int i = 0; i < SFX.length - 1; i++) {
                android.content.res.AssetFileDescriptor afd = getAssets().openFd("sfx/" + SFX[i] + ".wav");
                sfxIds[i] = sfx.load(afd, 1);
                afd.close();
            }
        } catch (Exception e) {
            Log.w("readbait-sfx", "initSound failed", e);
        }
    }

    public void sound(int k, float pan) {
        try {
            if (sfx == null) initSound();
            if (k < 0 || sfxIds == null || k >= sfxIds.length) return;
            if (k == SFX.length - 1) {
                // Play 5s final.wav via MediaPlayer on USAGE_MEDIA
                try {
                    if (finalPlayer != null) {
                        try { finalPlayer.stop(); } catch (Exception ignored) {}
                        try { finalPlayer.release(); } catch (Exception ignored) {}
                        finalPlayer = null;
                    }
                    android.content.res.AssetFileDescriptor afd = getAssets().openFd("sfx/final.wav");
                    android.media.MediaPlayer mp = new android.media.MediaPlayer();
                    mp.setAudioAttributes(new android.media.AudioAttributes.Builder()
                        .setUsage(android.media.AudioAttributes.USAGE_MEDIA)
                        .setContentType(android.media.AudioAttributes.CONTENT_TYPE_MUSIC).build());
                    mp.setDataSource(afd.getFileDescriptor(), afd.getStartOffset(), afd.getLength());
                    afd.close();
                    mp.setVolume(1.0f, 1.0f);
                    mp.setOnCompletionListener(new android.media.MediaPlayer.OnCompletionListener() {
                        @Override public void onCompletion(android.media.MediaPlayer p) {
                            try { p.release(); } catch (Exception ignored) {}
                        }
                    });
                    mp.prepare();
                    mp.start();
                    finalPlayer = mp;
                } catch (Exception e) {
                    Log.w("readbait-sfx", "final.wav play failed", e);
                }
                return;
            }
            float l = Math.min(1f, 1f - pan), r = Math.min(1f, 1f + pan);
            int stream = sfx.play(sfxIds[k], l, r, 1, 0, 1f);
            if (stream == 0) {
                Log.w("readbait-sfx", "play returned 0 for k=" + k + " ready=" + (sfxReady != null && sfxReady[k]));
            }
        } catch (Exception e) {
            Log.w("readbait-sfx", e);
        }
    }

    /** Gravity for a Legendary collection card's parallax (android.rs tilt_on / tilt):
     *  listened to only while that card is open; events come on the main thread. */
    private android.hardware.SensorEventListener tiltListener;
    private volatile float gravX, gravY;

    public void tiltOn(boolean on) {
        android.hardware.SensorManager sm = (android.hardware.SensorManager) getSystemService(SENSOR_SERVICE);
        if (sm == null) return;
        if (on && tiltListener == null) {
            android.hardware.Sensor s = sm.getDefaultSensor(android.hardware.Sensor.TYPE_GRAVITY);
            if (s == null) s = sm.getDefaultSensor(android.hardware.Sensor.TYPE_ACCELEROMETER);
            if (s == null) return;
            tiltListener = new android.hardware.SensorEventListener() {
                @Override public void onSensorChanged(android.hardware.SensorEvent e) { gravX = e.values[0]; gravY = e.values[1]; }
                @Override public void onAccuracyChanged(android.hardware.Sensor s, int a) {}
            };
            sm.registerListener(tiltListener, s, android.hardware.SensorManager.SENSOR_DELAY_GAME);
        } else if (!on && tiltListener != null) {
            sm.unregisterListener(tiltListener);
            tiltListener = null;
        }
    }

    public float tiltX() { return gravX; }

    public float tiltY() { return gravY; }

    /** Called from Rust (haptics.rs): 0 a light tick (a revolver cylinder click), 1 a firmer
     *  detent, 2 a heavy thud. Straight to the vibration motor: the window's
     *  performHapticFeedback tick constants do nothing on many phones and still report
     *  success. Vibrator.vibrate is thread-safe, so this returns at once on any thread.
     *  Every call is logged under "readbait-haptic" (adb logcat -s readbait-haptic). */
    public void haptic(final int kind) {
        try {
            Vibrator vb = vibrator();
            if (vb == null || !vb.hasVibrator()) {
                Log.d("readbait-haptic", "kind " + kind + ": no vibrator");
                return;
            }
            if (kind == 3) {
                // Heavy multi-pulse impact vibration for card reveal (USAGE_MEDIA avoids OEM touch-tick dampening)
                long[] timings = new long[]{0, 140, 45, 340, 50, 180};
                int[] amps = new int[]{0, 255, 0, 255, 0, 255};
                if (Build.VERSION.SDK_INT >= 26) {
                    VibrationEffect eff = vb.hasAmplitudeControl()
                        ? VibrationEffect.createWaveform(timings, amps, -1)
                        : VibrationEffect.createWaveform(timings, -1);
                    if (Build.VERSION.SDK_INT >= 33) {
                        android.os.VibrationAttributes va = new android.os.VibrationAttributes.Builder()
                            .setUsage(android.os.VibrationAttributes.USAGE_MEDIA)
                            .build();
                        vb.vibrate(eff, va);
                    } else {
                        android.media.AudioAttributes aa = new android.media.AudioAttributes.Builder()
                            .setUsage(android.media.AudioAttributes.USAGE_MEDIA)
                            .setContentType(android.media.AudioAttributes.CONTENT_TYPE_SONIFICATION)
                            .build();
                        vb.vibrate(eff, aa);
                    }
                } else {
                    vb.vibrate(timings, -1);
                }
                Log.d("readbait-haptic", "kind 3: heavy reveal impact");
                return;
            }
            int effect = kind == 0 ? VibrationEffect.EFFECT_TICK : kind == 1 ? VibrationEffect.EFFECT_CLICK : VibrationEffect.EFFECT_HEAVY_CLICK;
            boolean predefined = Build.VERSION.SDK_INT >= 29;
            if (predefined && Build.VERSION.SDK_INT >= 30) {
                // a phone that says it cannot play the effect gets a short pulse instead
                predefined = vb.areAllEffectsSupported(effect) != Vibrator.VIBRATION_EFFECT_SUPPORT_NO;
            }
            if (predefined) {
                vb.vibrate(VibrationEffect.createPredefined(effect));
                Log.d("readbait-haptic", "kind " + kind + ": predefined " + effect);
            } else {
                int ms = kind == 0 ? 10 : kind == 1 ? 14 : 30;
                int amp = !vb.hasAmplitudeControl() ? VibrationEffect.DEFAULT_AMPLITUDE : kind == 0 ? 80 : kind == 1 ? 160 : 255;
                vb.vibrate(VibrationEffect.createOneShot(ms, amp));
                Log.d("readbait-haptic", "kind " + kind + ": one-shot " + ms + " ms, amplitude " + amp);
            }
        } catch (Exception e) {
            Log.d("readbait-haptic", "kind " + kind + ": " + e);
        }
    }

    /** Called from Rust (android.rs): syncs the `:ocr` background foreground service. */
    public void syncOcrService(final boolean shouldRun) {
        runOnUiThread(new Runnable() {
            public void run() {
                if (shouldRun && !notifPermissionAsked && Build.VERSION.SDK_INT >= 33) {
                    notifPermissionAsked = true;
                    if (checkSelfPermission("android.permission.POST_NOTIFICATIONS")
                            != android.content.pm.PackageManager.PERMISSION_GRANTED) {
                        requestPermissions(new String[] { "android.permission.POST_NOTIFICATIONS" }, REQ_NOTIF);
                    }
                }
                OcrService.sync(Main.this, shouldRun);
            }
        });
    }

    /** Called from Rust: puts text on the clipboard. */
    public void copyText(final String text) {
        runOnUiThread(new Runnable() {
            public void run() {
                ClipboardManager cm = (ClipboardManager) getSystemService(CLIPBOARD_SERVICE);
                if (cm != null) cm.setPrimaryClip(ClipData.newPlainText("Readbait", text));
            }
        });
    }

    @Override
    protected void onActivityResult(int req, int res, final Intent data) {
        super.onActivityResult(req, res, data);
        if (req != PICK) return;
        final ArrayList<Uri> uris = new ArrayList<Uri>();
        if (res == RESULT_OK && data != null) {
            ClipData clip = data.getClipData();
            if (clip != null) {
                for (int k = 0; k < clip.getItemCount(); k++) uris.add(clip.getItemAt(k).getUri());
            } else if (data.getData() != null) {
                uris.add(data.getData());
            }
        }
        Log.i("readbait-pick", "onActivityResult req=" + req + " res=" + res + " data=" + data + " uris=" + uris.size());
        // copying a big PDF takes a while: not on the UI thread
        new Thread(new Runnable() {
            public void run() {
                File dir = new File(getFilesDir(), "picked");
                // a folder per pick: an earlier pick may still wait in the library's
                // line, and its files must not be overwritten
                File batch = new File(dir, Long.toString(System.nanoTime()));
                StringBuilder list = new StringBuilder();
                for (int k = 0; k < uris.size(); k++) {
                    Uri u = uris.get(k);
                    try {
                        String fname = name(u, k);
                        File out = new File(new File(batch, Integer.toString(k)), fname);
                        out.getParentFile().mkdirs();
                        InputStream in = "file".equals(u.getScheme())
                            ? new java.io.FileInputStream(u.getPath())
                            : getContentResolver().openInputStream(u);
                        if (in == null) {
                            Log.e("readbait-pick", "openInputStream returned null for " + u);
                            continue;
                        }
                        OutputStream o = new FileOutputStream(out);
                        byte[] buf = new byte[1 << 16];
                        int n;
                        long total = 0;
                        while ((n = in.read(buf)) > 0) { o.write(buf, 0, n); total += n; }
                        o.close();
                        in.close();
                        Log.i("readbait-pick", "copied " + fname + " (" + total + " bytes) from " + u);
                        list.append(out.getAbsolutePath()).append('\n');
                    } catch (Exception e) {
                        Log.e("readbait-pick", "failed to copy " + u, e);
                    }
                }
                try {
                    dir.mkdirs();
                    File tmp = new File(dir, "list.tmp");
                    FileOutputStream o = new FileOutputStream(tmp);
                    o.write(list.toString().getBytes("UTF-8"));
                    o.close();
                    tmp.renameTo(new File(dir, "list.txt"));
                } catch (Exception e) {
                    Log.e("readbait-pick", "failed to write list.txt", e);
                }
            }
        }).start();
    }

    String name(Uri uri, int k) {
        String n = null;
        try {
            Cursor c = getContentResolver().query(uri, new String[] {OpenableColumns.DISPLAY_NAME}, null, null, null);
            if (c != null) {
                if (c.moveToFirst()) n = c.getString(0);
                c.close();
            }
        } catch (Exception e) {
            Log.w("readbait-pick", "query DISPLAY_NAME failed for " + uri, e);
        }
        if (n == null || n.isEmpty()) {
            String seg = uri.getLastPathSegment();
            if (seg != null && !seg.isEmpty()) {
                int slash = seg.lastIndexOf('/');
                if (slash >= 0) seg = seg.substring(slash + 1);
                int colon = seg.lastIndexOf(':');
                if (colon >= 0) seg = seg.substring(colon + 1);
                n = seg;
            }
        }
        if (n == null || n.isEmpty()) n = "file" + k;
        return n.replace('/', '_');
    }
}
