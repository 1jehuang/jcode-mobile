package org.jcode.mobile;

import android.app.Activity;
import android.app.Dialog;
import android.media.MediaDataSource;
import android.media.MediaPlayer;
import android.os.Handler;
import android.os.Looper;
import android.view.Gravity;
import android.view.SurfaceHolder;
import android.view.SurfaceView;
import android.view.View;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.SeekBar;
import android.widget.TextView;
import android.widget.Toast;

/** One foreground attachment. No URI resolver, cache file, or external player. */
final class AttachmentVideo implements SurfaceHolder.Callback {
    private static final String ERROR = "This device couldn't play this video.";

    // MediaPlayer reads on binder threads. Drop the JNI copy even when opening
    // fails before the player can take ownership of the source.
    static final class Source extends MediaDataSource {
        private byte[] bytes;
        Source(byte[] bytes) { this.bytes = bytes; }
        @Override public synchronized long getSize() { return bytes == null ? 0 : bytes.length; }
        @Override public synchronized int readAt(long position, byte[] out, int offset, int size) {
            if (size == 0) return 0;
            if (bytes == null || position < 0 || position >= bytes.length) return -1;
            int count = Math.min(size, bytes.length - (int)position);
            System.arraycopy(bytes, (int)position, out, offset, count);
            return count;
        }
        @Override public synchronized void close() { bytes = null; }
    }

    private final Source source;
    private final Handler main = new Handler(Looper.getMainLooper());
    private Dialog dialog;
    private MediaPlayer player;
    private SurfaceView surface;
    private TextView status;
    private Button toggle;
    private SeekBar seek;
    private int width, height;

    AttachmentVideo(byte[] bytes) { source = new Source(bytes); }

    void show(Activity activity, Runnable dismissed) {
        try {
            dialog = new Dialog(activity, android.R.style.Theme_Material_NoActionBar) {
                @Override protected void onStop() {
                    release();
                    dismissed.run();
                    super.onStop();
                }
            };
            LinearLayout page = new LinearLayout(activity);
            page.setOrientation(LinearLayout.VERTICAL);
            page.setFitsSystemWindows(true);
            FrameLayout frame = new FrameLayout(activity);
            surface = new SurfaceView(activity) {
                @Override protected void onMeasure(int w, int h) {
                    if (width <= 0 || height <= 0) { super.onMeasure(w, h); return; }
                    float fit = Math.min(MeasureSpec.getSize(w) / (float)width, MeasureSpec.getSize(h) / (float)height);
                    setMeasuredDimension(Math.round(width * fit), Math.round(height * fit));
                }
            };
            surface.getHolder().addCallback(this);
            frame.addView(surface, new FrameLayout.LayoutParams(-1, -1, Gravity.CENTER));
            status = new TextView(activity);
            status.setText("Opening video…");
            status.setAccessibilityLiveRegion(View.ACCESSIBILITY_LIVE_REGION_POLITE);
            frame.addView(status, new FrameLayout.LayoutParams(-2, -2, Gravity.CENTER));
            page.addView(frame, new LinearLayout.LayoutParams(-1, 0, 1));

            LinearLayout controls = new LinearLayout(activity);
            controls.setGravity(Gravity.CENTER_VERTICAL);
            toggle = new Button(activity);
            toggle.setText("Play");
            toggle.setEnabled(false);
            toggle.setOnClickListener(v -> togglePlayback());
            controls.addView(toggle);
            seek = new SeekBar(activity);
            seek.setEnabled(false);
            seek.setContentDescription("Video position");
            seek.setOnSeekBarChangeListener(new SeekBar.OnSeekBarChangeListener() {
                // Seek once on release, or immediately for key/accessibility input.
                public void onProgressChanged(SeekBar bar, int ms, boolean user) {
                    if (user && !bar.isPressed()) seekTo(ms);
                }
                public void onStartTrackingTouch(SeekBar bar) {}
                public void onStopTrackingTouch(SeekBar bar) { seekTo(bar.getProgress()); }
            });
            controls.addView(seek, new LinearLayout.LayoutParams(0, -2, 1));
            Button close = new Button(activity);
            close.setText("Close");
            close.setOnClickListener(v -> close());
            controls.addView(close);
            page.addView(controls, new LinearLayout.LayoutParams(-1, -2));
            dialog.setContentView(page);
            dialog.show();
            dialog.getWindow().setLayout(-1, -1);
            main.postDelayed(this::fail, 15000);
        } catch (RuntimeException | OutOfMemoryError unavailable) {
            close();
            dismissed.run();
            Toast.makeText(activity, ERROR, Toast.LENGTH_LONG).show();
        }
    }

    @Override public void surfaceCreated(SurfaceHolder holder) {
        if (source.getSize() == 0) return;
        try {
            if (player != null) { player.setDisplay(holder); return; }
            player = new MediaPlayer();
            player.setDisplay(holder);
            player.setScreenOnWhilePlaying(true);
            player.setOnErrorListener((p, what, extra) -> { fail(); return true; });
            player.setOnInfoListener((p, what, extra) -> {
                if (what != MediaPlayer.MEDIA_INFO_VIDEO_NOT_PLAYING) return false;
                fail();
                return true;
            });
            player.setOnPreparedListener(p -> {
                if (p != player) return;
                width = p.getVideoWidth();
                height = p.getVideoHeight();
                if (width <= 0 || height <= 0) { fail(); return; }
                surface.requestLayout();
                status.setVisibility(View.GONE);
                toggle.setEnabled(true);
                seek.setMax(p.getDuration());
                seek.setEnabled(seek.getMax() > 0);
                togglePlayback();
            });
            player.setOnCompletionListener(p -> {
                main.removeCallbacksAndMessages(null);
                toggle.setText("Replay");
                seek.setProgress(seek.getMax());
            });
            player.setDataSource(source);
            player.prepareAsync();
        } catch (RuntimeException | OutOfMemoryError invalid) { fail(); }
    }

    @Override public void surfaceChanged(SurfaceHolder holder, int format, int w, int h) {}
    @Override public void surfaceDestroyed(SurfaceHolder holder) {
        if (player != null) player.setDisplay(null);
    }

    private void seekTo(int ms) {
        if (player == null) return;
        try { player.seekTo(ms, MediaPlayer.SEEK_CLOSEST); }
        catch (IllegalStateException unavailable) { fail(); }
    }

    private void togglePlayback() {
        if (player == null) return;
        try {
            boolean play = !player.isPlaying();
            if (play) player.start(); else player.pause();
            toggle.setText(play ? "Pause" : "Play");
            main.removeCallbacksAndMessages(null);
            if (play) main.postDelayed(this::progress, 250);
        } catch (IllegalStateException unavailable) { fail(); }
    }

    private void progress() {
        if (player == null) return;
        if (!seek.isPressed()) seek.setProgress(player.getCurrentPosition());
        main.postDelayed(this::progress, 250);
    }

    private void fail() {
        release();
        surface.setVisibility(View.GONE);
        toggle.setVisibility(View.GONE);
        seek.setVisibility(View.GONE);
        status.setText(ERROR);
        status.setVisibility(View.VISIBLE);
    }

    private void release() {
        main.removeCallbacksAndMessages(null);
        source.close();
        if (player != null) { player.release(); player = null; }
    }

    void close() {
        release();
        if (dialog != null && dialog.isShowing()) dialog.dismiss();
    }
}
