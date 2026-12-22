package org.jcode.mobile;

import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.graphics.Paint;
import android.graphics.Rect;
import android.graphics.Typeface;
import android.media.MediaExtractor;
import android.media.MediaFormat;
import android.media.MediaMetadataRetriever;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.util.Arrays;
import java.util.Locale;
import java.util.concurrent.Callable;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.FutureTask;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;
import java.util.concurrent.atomic.AtomicBoolean;

/** Direct Cloud gets a newly drawn JPEG, never the clip, audio or metadata. */
final class VideoSheet {
    private static final int FRAME = 960, SIDE = 1920, MAX_JPEG = 1536 * 1024;
    private static final int HEADER = 56, LABEL = 42, GAP = 6;
    private static final long MAX_DURATION_MS = 86_400_000;
    private static final AtomicBoolean BUSY = new AtomicBoolean();

    static byte[] make(byte[] bytes) {
        return run(() -> render(bytes), 8000);
    }

    // No queue. A native seek can outlive interruption, so only the worker
    // releases the slot. Its private FutureTask cannot deliver a late result.
    static byte[] run(Callable<byte[]> render, long timeoutMs) {
        if (Thread.currentThread().isInterrupted() || !BUSY.compareAndSet(false, true)) return null;
        long deadline = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(timeoutMs);
        FutureTask<byte[]> result;
        Thread worker;
        try {
            result = new FutureTask<>(() -> {
                try { return render.call(); }
                finally { BUSY.set(false); }
            });
            worker = new Thread(result, "jcode-video-sheet");
            worker.setDaemon(true);
            worker.start();
        } catch (RuntimeException | OutOfMemoryError unavailable) {
            BUSY.set(false);
            return null;
        }
        try {
            byte[] jpeg = result.get(deadline - System.nanoTime(), TimeUnit.NANOSECONDS);
            if (deadline - System.nanoTime() <= 0 || Thread.currentThread().isInterrupted()) return null;
            return jpeg != null && jpeg.length > 0 && jpeg.length <= MAX_JPEG ? jpeg : null;
        } catch (InterruptedException canceled) { Thread.currentThread().interrupt(); }
        catch (ExecutionException failed) { return null; }
        catch (TimeoutException expired) { /* Don't wait for decoder teardown. */ }
        worker.interrupt();
        return null;
    }

    static boolean canDecode(int width, int height) {
        return width > 0 && width <= 4096 && height > 0 && height <= 4096 && width * height <= 4096 * 3072;
    }

    // Metadata is in milliseconds, seeks in microseconds. Use the midpoint
    // of each interval across the whole clip, with fewer for sub-second clips.
    static long[] offsetsUs(long durationMs) {
        if (durationMs <= 0 || durationMs > MAX_DURATION_MS) return new long[0];
        int count = (int)((Math.min(durationMs, 1000) * 6 + 999) / 1000);
        long[] times = new long[count];
        for (int i = 0; i < count; i++) times[i] = (2 * i + 1) * durationMs * 500 / count;
        return times;
    }

    // On WebM even OPTION_CLOSEST can return the first frame of a cluster
    // for several different times. Label only distinct, seekable frames.
    static long[] distinctSeeks(long[] times, long durationUs) {
        int used = 0;
        for (long time : times) {
            if (time >= 0 && time < durationUs && (used == 0 || time > times[used - 1])) times[used++] = time;
        }
        return Arrays.copyOf(times, used);
    }

    private static long[] webmSeeks(byte[] bytes, long[] times, long durationMs) throws IOException {
        try (AttachmentVideo.Source source = new AttachmentVideo.Source(bytes)) {
            MediaExtractor extractor = new MediaExtractor();
            try {
                extractor.setDataSource(source);
                for (int track = 0; track < extractor.getTrackCount(); track++) {
                    String mime = extractor.getTrackFormat(track).getString(MediaFormat.KEY_MIME);
                    if (mime == null || !mime.startsWith("video/")) continue;
                    extractor.selectTrack(track);
                    for (int i = 0; i < times.length; i++) {
                        if (Thread.currentThread().isInterrupted()) return new long[0];
                        extractor.seekTo(times[i], MediaExtractor.SEEK_TO_CLOSEST_SYNC);
                        times[i] = extractor.getSampleTime();
                    }
                    return distinctSeeks(times, durationMs * 1000);
                }
                return new long[0];
            } finally { extractor.release(); }
        }
    }

    static String timestamp(long us) {
        // OPTION_CLOSEST does not report the actual presentation timestamp.
        if (us < 0 || us > MAX_DURATION_MS * 1000) return null;
        long ticks = (us + 5000) / 10000;
        return String.format(Locale.ROOT, "~%d:%02d.%02d", ticks / 6000, ticks / 100 % 60, ticks % 100);
    }

    static final class Layout {
        final int frameWidth, frameHeight, width, height, columns, columnWidth, cellWidth, cellHeight;

        Layout(int w, int h, int count) {
            if (w < 1 || w > FRAME || h < 1 || h > FRAME || count < 1 || count > 6) throw new IllegalArgumentException();
            frameWidth = w;
            frameHeight = h;
            if (count <= 3) columns = w > h ? 1 : count;
            else columns = count == 4 || w > h ? 2 : 3;
            int rows = (count + columns - 1) / columns;
            int horizontal = (columns - 1) * GAP, vertical = HEADER + rows * LABEL + (rows - 1) * GAP;
            double scale = Math.min(1, Math.min((SIDE - horizontal) / (double)(w * columns),
                    (SIDE - vertical) / (double)(h * rows)));
            cellWidth = Math.max(1, (int)(w * scale));
            cellHeight = Math.max(1, (int)(h * scale));
            columnWidth = Math.max(480 / columns, cellWidth); // Text fits even on tiny frames.
            width = columns * columnWidth + horizontal;
            height = rows * cellHeight + vertical;
        }

        int left(int index) { return index % columns * (columnWidth + GAP) + (columnWidth - cellWidth) / 2; }
        int top(int index) { return HEADER + LABEL + index / columns * (cellHeight + LABEL + GAP); }
    }

    private static byte[] render(byte[] bytes) throws IOException {
        Bitmap sheet = null;
        try (AttachmentVideo.Source source = new AttachmentVideo.Source(bytes)) {
            MediaMetadataRetriever video = new MediaMetadataRetriever();
            try {
                video.setDataSource(source);
                if (!"yes".equals(video.extractMetadata(MediaMetadataRetriever.METADATA_KEY_HAS_VIDEO))) return null;
                int w = Integer.parseInt(video.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_WIDTH));
                int h = Integer.parseInt(video.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_HEIGHT));
                if (!canDecode(w, h)) return null;
                long durationMs = Long.parseLong(video.extractMetadata(MediaMetadataRetriever.METADATA_KEY_DURATION));
                long[] times = offsetsUs(durationMs);
                if (times.length == 0) return null;
                String mime = video.extractMetadata(MediaMetadataRetriever.METADATA_KEY_MIMETYPE);
                if ("video/webm".equals(mime) || "video/x-matroska".equals(mime)) {
                    times = webmSeeks(bytes, times, durationMs);
                    if (times.length == 0) return null;
                }
                int edge = Math.min(FRAME, Math.max(w, h));
                Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG | Paint.FILTER_BITMAP_FLAG);
                paint.setColor(Color.WHITE);
                paint.setTypeface(Typeface.DEFAULT_BOLD);
                paint.setTextAlign(Paint.Align.CENTER);
                Layout layout = null;
                Canvas canvas = null;
                int index = 0;
                for (long time : times) {
                    if (Thread.currentThread().isInterrupted()) return null;
                    // The retriever applies track rotation. Fit to a square and
                    // lay out the returned upright pixels, not the coded size.
                    Bitmap frame = video.getScaledFrameAtTime(time, MediaMetadataRetriever.OPTION_CLOSEST, edge, edge);
                    if (frame == null) continue;
                    try {
                        if (Thread.currentThread().isInterrupted() || frame.getWidth() > FRAME || frame.getHeight() > FRAME) return null;
                        if (layout == null) {
                            layout = new Layout(frame.getWidth(), frame.getHeight(), times.length);
                            sheet = Bitmap.createBitmap(layout.width, layout.height, Bitmap.Config.ARGB_8888);
                            canvas = new Canvas(sheet);
                            canvas.drawColor(Color.BLACK);
                            paint.setTextSize(34);
                            text(canvas, paint, "Video frames · No audio", layout.width / 2f, HEADER / 2f);
                            paint.setTextSize(26);
                        } else if (frame.getWidth() != layout.frameWidth || frame.getHeight() != layout.frameHeight) continue;
                        int x = layout.left(index), y = layout.top(index);
                        text(canvas, paint, timestamp(time), x + layout.cellWidth / 2f, y - LABEL / 2f);
                        canvas.drawBitmap(frame, null, new Rect(x, y, x + layout.cellWidth, y + layout.cellHeight), paint);
                        index++;
                    } finally { frame.recycle(); } // Never retain six bitmaps alongside the sheet.
                }
            } finally { video.release(); } // close() is unavailable on API 27 and 28.
            return sheet == null ? null : jpeg(sheet);
        } finally { if (sheet != null) sheet.recycle(); }
    }

    private static void text(Canvas canvas, Paint paint, String label, float x, float y) {
        canvas.drawText(label, x, y - (paint.ascent() + paint.descent()) / 2, paint);
    }

    // Keep just one overflow byte so even a noisy frame cannot grow the
    // stream past the budget while trying the higher quality settings.
    static final class JpegBuffer extends ByteArrayOutputStream {
        JpegBuffer() { super(MAX_JPEG + 1); }
        @Override public void write(int b) { if (count <= MAX_JPEG) super.write(b); }
        @Override public void write(byte[] b, int off, int len) { super.write(b, off, Math.min(len, MAX_JPEG + 1 - count)); }
    }

    private static byte[] jpeg(Bitmap sheet) {
        JpegBuffer out = new JpegBuffer();
        for (int quality : new int[]{82, 62, 42}) {
            if (Thread.currentThread().isInterrupted()) return null;
            out.reset();
            if (!sheet.compress(Bitmap.CompressFormat.JPEG, quality, out) || out.size() == 0) return null;
            if (out.size() <= MAX_JPEG) return out.toByteArray();
        }
        return null;
    }
}
