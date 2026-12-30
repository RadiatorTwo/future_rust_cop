package io.github.future_rust_cop.fcop;

import android.app.NativeActivity;
import android.content.Intent;
import android.os.ParcelFileDescriptor;
import android.os.VibrationEffect;
import android.os.Vibrator;

/**
 * The app's activity: Android's NativeActivity (the game is libfcop_android.so) with the one
 * thing it cannot do from native code, the system's file picker, whose result comes only to
 * onActivityResult. The game (src/android.rs) calls pickImage through JNI and reads picked.
 */
public class FcopActivity extends NativeActivity {
    /** The picker's answer: WAITING, CANCELLED or an open file descriptor (the game closes it). */
    public static volatile int picked = -1;
    public static final int WAITING = -2;
    public static final int CANCELLED = -1;
    private static final int PICK = 1;

    /** Open the system's picker for a CD image (any thread). */
    public void pickImage() {
        picked = WAITING;
        runOnUiThread(() -> {
            Intent i = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            i.addCategory(Intent.CATEGORY_OPENABLE);
            // .iso and .bin files have no one MIME type
            i.setType("*/*");
            try {
                startActivityForResult(i, PICK);
            } catch (Exception e) {
                picked = CANCELLED;
            }
        });
    }

    /**
     * The phone's vibration for the touch controls (src/platform/touchpad.rs): strength 1...255
     * for ms milliseconds, 0 stops it (any thread).
     */
    public void vibrate(int ms, int strength) {
        Vibrator v = (Vibrator) getSystemService(VIBRATOR_SERVICE);
        if (v == null || !v.hasVibrator()) {
            return;
        }
        if (strength <= 0) {
            v.cancel();
            return;
        }
        int amplitude = v.hasAmplitudeControl() ? Math.min(strength, 255) : VibrationEffect.DEFAULT_AMPLITUDE;
        v.vibrate(VibrationEffect.createOneShot(ms, amplitude));
    }

    /** End the activity (any thread). */
    public void end() {
        runOnUiThread(this::finish);
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        if (request != PICK) {
            super.onActivityResult(request, result, data);
            return;
        }
        int fd = CANCELLED;
        if (result == RESULT_OK && data != null && data.getData() != null) {
            try {
                ParcelFileDescriptor p = getContentResolver().openFileDescriptor(data.getData(), "r");
                if (p != null) {
                    fd = p.detachFd();
                }
            } catch (Exception e) {
                fd = CANCELLED;
            }
        }
        picked = fd;
    }
}
