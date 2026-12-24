package org.jcode.mobile;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.IOException;
import java.io.InterruptedIOException;
import java.math.BigInteger;
import java.nio.file.Files;
import java.security.MessageDigest;
import java.util.Arrays;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicReference;

/** Host JVM only. From the repository root, with a temporary classes directory:
 * javac --release 8 -cp "$ANDROID_JAR" -sourcepath android/app/src/main/java -d "$CLASSES" android/tests/MediaPickerContract.java
 * java -cp "$CLASSES:$ANDROID_JAR" org.jcode.mobile.MediaPickerContract
 */
public final class MediaPickerContract {
    private static void check(boolean ok) { if (!ok) throw new AssertionError(); }

    private static void bounds(int limit) throws Exception {
        byte[] exact = new byte[limit];
        exact[limit - 1] = 42;
        check(Arrays.equals(exact, AndroidServices.readBounded(new ByteArrayInputStream(exact), limit, () -> true)));
        ByteArrayInputStream large = new ByteArrayInputStream(new byte[limit + 2]);
        check(AndroidServices.readBounded(large, limit, () -> true) == null);
        check(large.available() == 1); // No provider reads past the single oversize probe.
    }

    private static String stagedMime(File cache, byte[] source, int limit, boolean camera, byte output) throws Exception {
        class Provider extends ByteArrayInputStream {
            boolean closed;
            Provider() { super(source); }
            @Override public int read(byte[] b, int off, int len) {
                return super.read(b, off, Math.min(4093, len)); // Short provider reads.
            }
            @Override public void close() { check(!closed && available() == 0); closed = true; }
        }
        Provider stream = new Provider();
        VideoInput clip = VideoInput.read(cache, "video/quicktime", limit, 1, camera, () -> true, stream,
                (staged, share, current) -> {
                    check(stream.closed && share == limit && Arrays.equals(source, Files.readAllBytes(staged.toPath())));
                    return new byte[]{output}; // Stand in for MediaMuxer's varying output.
                });
        check("video/mp4".equals(clip.mime) && Arrays.equals(clip.bytes, new byte[]{output}));
        return clip.callbackMime();
    }

    private static void movieKeys(File cache) throws Exception {
        int chunk = 64 * 1024;
        byte[] source = new byte[2 * chunk + 1];
        for (int i = 0; i < source.length; i++) source[i] = (byte)(i * 31 + 7);
        source[chunk] = (byte)0xff; // The single-byte probe is data, not EOF.
        byte[] digest = MessageDigest.getInstance("SHA-256").digest(source);
        String tag = ";jcode-source=" + new BigInteger(1, Arrays.copyOf(digest, 8)).toString(16);
        VideoInput direct = VideoInput.read(null, "video/quicktime", source.length, 1, false, () -> true,
                new ByteArrayInputStream(source));
        check("video/quicktime".equals(direct.mime) && (direct.mime + tag).equals(direct.callbackMime()));
        String expected = "video/mp4" + tag;
        check(expected.equals(stagedMime(cache, source, chunk, false, (byte)1)));
        check(expected.equals(stagedMime(cache, source, chunk, false, (byte)2)));
        check(expected.equals(stagedMime(cache, source, 2 * chunk, false, (byte)3)));
        for (int i : new int[]{0, chunk - 1, chunk, chunk + 1, source.length - 1}) {
            source[i] ^= 1;
            check(!expected.equals(stagedMime(cache, source, chunk, false, (byte)1)));
            source[i] ^= 1;
        }
        VideoInput camera = VideoInput.read(null, "video/mp4", source.length, 1, true, () -> true,
                new ByteArrayInputStream(source));
        check("video/mp4".equals(camera.callbackMime()));
        check("video/mp4".equals(stagedMime(cache, source, chunk, true, (byte)1)));
    }

    private static void providerVideo() throws Exception {
        int limit = 128 * 1024;
        // DocumentsUI can advertise a QuickTime file as video/mp4. Only the
        // major brand identifies it, not a compatible brand or the filename.
        byte[] mov = {0, 0, 0, 20, 'f','t','y','p', 'q','t',' ',' ', 0, 0, 2, 0, 'q','t',' ',' '};
        VideoInput quicktime = VideoInput.read(null, "video/mp4", limit, 1, false, () -> true,
                new ByteArrayInputStream(mov));
        check(quicktime.callbackMime().startsWith("video/quicktime;jcode-source=") && Arrays.equals(mov, quicktime.bytes));
        check(VideoInput.read(null, "video/mp4", limit, 1, false, () -> true,
                new ByteArrayInputStream(mov, 0, 16)).mime.equals("video/mp4"));
        mov[8] = 'i'; mov[9] = 's'; mov[10] = 'o'; mov[11] = 'm';
        check(VideoInput.read(null, "video/mp4", limit, 1, false, () -> true,
                new ByteArrayInputStream(mov)).mime.equals("video/mp4"));
        byte[] bytes = new byte[limit];
        bytes[limit - 1] = 35;
        // A fitting original never needs a cache or an encoder, even in a batch.
        VideoInput direct = VideoInput.read(null, "video/quicktime", limit, 4, false, () -> true,
                new ByteArrayInputStream(bytes));
        check("video/quicktime".equals(direct.mime) && Arrays.equals(direct.bytes, bytes));
        ByteArrayOutputStream copied = new ByteArrayOutputStream();
        check(VideoInput.copy(new ByteArrayInputStream(bytes), copied, limit - 1, () -> true) == 35);
        check(copied.size() == limit - 1);
        ByteArrayInputStream tiny = new ByteArrayInputStream(new byte[limit + 8]);
        check(VideoInput.read(null, "video/mp4", limit, 3, false, () -> true, tiny) == null && tiny.available() == 7);
        File cache = Files.createTempDirectory("video-input-test-").toFile();
        try {
            movieKeys(cache);
            ByteArrayInputStream canceled = new ByteArrayInputStream(new byte[limit * 3]);
            try {
                VideoInput.read(cache, "video/mp4", limit, 1, false, () -> canceled.available() >= limit * 2, canceled);
                throw new AssertionError("Staged after picker cancellation");
            } catch (InterruptedIOException expected) { check(canceled.available() == limit * 2 - 1); }
            try {
                VideoInput.read(cache, "video/mp4", limit, 1, false, () -> true, new ByteArrayInputStream(new byte[limit + 5]) {
                    @Override public void close() throws IOException { throw new IOException("Provider close failed"); }
                });
                throw new AssertionError("Accepted a provider failure");
            } catch (IOException expected) { check("Provider close failed".equals(expected.getMessage())); }
            check(cache.list().length == 0);
        } finally { check(cache.delete()); }
    }

    private static void orderedBudget() throws Exception {
        check(AndroidServices.class.getMethod("advancePick", long.class, int.class).getReturnType() == void.class);
        AndroidServices.PickBatch batch = new AndroidServices.PickBatch(123);
        batch.advance(122, 700);
        check(batch.next(1) == -1); // Late acknowledgement from an earlier request.
        batch.advance(123, 713109);
        batch.advance(123, 0);
        check(batch.next(100) == 713109 && batch.next(1) == -1);
        batch.advance(123, Integer.MAX_VALUE);
        check(batch.next(100) == 1024 * 1024);
        batch.advance(123, 0);
        check(batch.next(100) == 0); // Exhausted budget isn't cancellation.
        CountDownLatch reading = new CountDownLatch(1);
        AtomicReference<Integer> reply = new AtomicReference<>();
        Thread worker = new Thread(() -> { reading.countDown(); reply.set(batch.next(30000)); });
        worker.setDaemon(true);
        worker.start();
        check(reading.await(2, TimeUnit.SECONDS));
        batch.cancel();
        worker.join(2000);
        check(!worker.isAlive() && reply.get() == -1);
    }

    private static void sheetTiming() {
        for (long ms : new long[]{Long.MIN_VALUE, -1, 0, 86_400_001, Long.MAX_VALUE}) {
            check(VideoSheet.offsetsUs(ms).length == 0);
        }
        check(Arrays.equals(VideoSheet.offsetsUs(100), new long[]{50_000}));
        check(Arrays.equals(VideoSheet.offsetsUs(12_000), new long[]{1_000_000, 3_000_000, 5_000_000, 7_000_000, 9_000_000, 11_000_000}));
        check(VideoSheet.offsetsUs(86_400_000)[5] == 79_200_000_000L);
        check(Arrays.equals(VideoSheet.distinctSeeks(new long[]{0, 0, 0, 3_000_000, 3_000_000, 3_000_000}, 6_000_000),
                new long[]{0, 3_000_000}));
        check(Arrays.equals(VideoSheet.distinctSeeks(new long[]{-1, 2, 1, 3, 6, 7}, 6), new long[]{2, 3}));
        check(VideoSheet.distinctSeeks(new long[]{-1, -1, 6}, 6).length == 0);
        for (int ms = 1; ms <= 1100; ms++) {
            long[] times = VideoSheet.offsetsUs(ms);
            check(times.length == Math.min(6, Math.ceil(ms * 0.006)));
            check(times[0] > 0 && times[times.length - 1] < ms * 1000L);
            for (int i = 1; i < times.length; i++) check(times[i] > times[i - 1]);
        }
        check("~0:00.00".equals(VideoSheet.timestamp(0)));
        check("~1:00.00".equals(VideoSheet.timestamp(59_999_000)));
        check("~1:01.23".equals(VideoSheet.timestamp(61_234_000)));
        check(VideoSheet.timestamp(-1) == null && VideoSheet.timestamp(Long.MAX_VALUE) == null);
    }

    private static void sheetLayout() {
        check(VideoSheet.canDecode(2160, 3840) && VideoSheet.canDecode(4096, 3072));
        check(!VideoSheet.canDecode(4096, 3073) && !VideoSheet.canDecode(3073, 4096));
        for (int edge : new int[]{-1, 0, 4097, Integer.MAX_VALUE}) {
            check(!VideoSheet.canDecode(edge, 100) && !VideoSheet.canDecode(100, edge));
        }
        check(new VideoSheet.Layout(540, 960, 6).columns == 3);
        check(new VideoSheet.Layout(960, 540, 6).columns == 2);
        for (int[] invalid : new int[][]{{1, 1, 0}, {1, 1, 7}, {0, 1, 1}, {1, 961, 1}}) {
            try {
                new VideoSheet.Layout(invalid[0], invalid[1], invalid[2]);
                throw new AssertionError("Invalid sheet layout accepted");
            } catch (IllegalArgumentException expected) {}
        }
        for (int w : new int[]{1, 540, 960}) for (int h : new int[]{1, 540, 960}) for (int n = 1; n <= 6; n++) {
            VideoSheet.Layout grid = new VideoSheet.Layout(w, h, n);
            check(grid.width >= 480 && grid.width <= 1920 && grid.height <= 1920);
            check(grid.columnWidth >= 160 && grid.cellWidth >= 1 && grid.cellHeight >= 1);
            for (int i = 0; i < n; i++) {
                check(grid.left(i) >= 0 && grid.left(i) + grid.cellWidth <= grid.width);
                check(grid.top(i) >= 56 + 42 && grid.top(i) + grid.cellHeight <= grid.height);
                if (i > 0) check(grid.top(i) >= grid.top(i - 1) + grid.cellHeight + 42 ||
                        (grid.top(i) == grid.top(i - 1) && grid.left(i) >= grid.left(i - 1) + grid.columnWidth));
            }
        }
    }

    private static void sheetWorker() throws Exception {
        check(AndroidServices.class.getMethod("videoSheet", byte[].class).getReturnType() == byte[].class);
        int cap = 1536 * 1024;
        VideoSheet.JpegBuffer out = new VideoSheet.JpegBuffer();
        out.write(new byte[cap]);
        check(out.size() == cap);
        out.write(new byte[4096]);
        out.write(1);
        check(out.size() == cap + 1);
        out.reset();
        out.write(42);
        check(Arrays.equals(out.toByteArray(), new byte[]{42}));
        Thread.currentThread().interrupt();
        check(VideoSheet.run(() -> new byte[]{1}, 1000) == null && Thread.interrupted());
        check(VideoSheet.run(() -> null, 1000) == null);
        check(VideoSheet.run(() -> new byte[0], 1000) == null);
        check(VideoSheet.run(() -> { throw new IllegalArgumentException(); }, 1000) == null);
        check(VideoSheet.run(() -> { throw new OutOfMemoryError(); }, 1000) == null);
        check(VideoSheet.run(() -> new byte[cap + 1], 1000) == null);
        check(VideoSheet.run(() -> new byte[cap], 1000).length == cap);

        // Simulate a native seek that continues even after the caller times out.
        AtomicReference<Thread> decoder = new AtomicReference<>();
        CountDownLatch interrupted = new CountDownLatch(1), release = new CountDownLatch(1);
        check(VideoSheet.run(() -> {
            decoder.set(Thread.currentThread());
            try { release.await(5, TimeUnit.SECONDS); }
            catch (InterruptedException canceled) {
                interrupted.countDown();
                release.await(5, TimeUnit.SECONDS);
            }
            return new byte[]{1};
        }, 100) == null);
        try {
            check(interrupted.await(2, TimeUnit.SECONDS) && decoder.get() != Thread.currentThread());
            check(VideoSheet.run(() -> new byte[]{2}, 1000) == null);
        } finally { release.countDown(); }
        decoder.get().join(2000);
        check(Arrays.equals(VideoSheet.run(() -> new byte[]{3}, 1000), new byte[]{3}));
    }

    private static void encoding() {
        final int mb = 1024 * 1024;
        check(VideoTranscode.canRemuxAudio("audio/mp4a-latm"));
        check(VideoTranscode.canRemuxAudio("audio/3gpp")); // Camera2 AMR-NB
        check(VideoTranscode.canRemuxAudio("audio/amr-wb"));
        for (String unsupported : new String[]{null, "", "audio/opus", "audio/raw", "video/3gpp"}) {
            check(!VideoTranscode.canRemuxAudio(unsupported));
        }
        VideoTranscode.Plan full = VideoTranscode.Plan.forClip(1920, 1080, 90_000_000, 16 * mb, 1_440_000, 90);
        check(full.width == 1280 && full.height == 720 && full.fps == 30);
        VideoTranscode.Plan small = VideoTranscode.Plan.forClip(1080, 1920, 20_000_000, mb, 320_000, 90);
        check(small.width == 272 && small.height == 480 && small.fps == 15);
        check(small.bps * 20 / 8 + 320_000 < mb);
        check(small.bps < VideoTranscode.Plan.forClip(1080, 1920, 20_000_000, mb, 0, 90).bps);
        check(small.bps > VideoTranscode.Plan.forClip(1080, 1920, 20_000_000, mb, 320_000, 70).bps);
        // A short clip needn't be downscaled as aggressively, but never upscale.
        VideoTranscode.Plan shortClip = VideoTranscode.Plan.forClip(640, 480, 1_000_000, mb, 16_000, 90);
        check(shortClip.width == 640 && shortClip.height == 480 && shortClip.bps == 4_000_000);
        for (int w : new int[]{0, 32, 721, 8192, Integer.MAX_VALUE}) {
            check(VideoTranscode.Plan.forClip(w, 720, 1_000_000, mb, 0, 90) == null);
        }
        for (long us : new long[]{Long.MIN_VALUE, 0, 300_000_001, Long.MAX_VALUE}) {
            check(VideoTranscode.Plan.forClip(1280, 720, us, 16 * mb, 0, 90) == null);
            check(!VideoTranscode.covers(us, us));
        }
        check(VideoTranscode.Plan.forClip(1280, 720, 90_000_000, mb, 0, 90) == null);
        check(VideoTranscode.Plan.forClip(1280, 720, 5_000_000, mb, mb - 1, 90) == null);
        check(VideoTranscode.Plan.forClip(1280, 720, 1, mb, mb - 1, 90) == null);
        check(VideoTranscode.Plan.forClip(1280, 720, 1, 65535, 0, 90) == null);
        check(VideoTranscode.covers(20_000_000, 19_933_333));
        check(!VideoTranscode.covers(90_000_000, 89_899_999));
        check(!VideoTranscode.covers(5_000_000, 0));
        check(!VideoTranscode.covers(1_000_000, Long.MAX_VALUE));
    }

    public static void main(String[] args) throws Exception {
        check(AndroidServices.class.getMethod("pick", long.class, int.class, int.class, boolean.class).getReturnType() == boolean.class);
        check(AndroidServices.class.getMethod("pick", long.class, int.class, int.class, boolean.class, int.class).getReturnType() == boolean.class);
        check(AndroidServices.videoBudget(false, 0) == 16 * 1024 * 1024);
        check(AndroidServices.videoBudget(true, Integer.MAX_VALUE) == 1024 * 1024);
        check(AndroidServices.videoBudget(true, -1) == 0);
        check(AndroidServices.videoBudget(true, 713109) == 713109);
        check(AndroidServices.recordingSeconds(false, 0) == 90);
        check(AndroidServices.recordingSeconds(true, Integer.MAX_VALUE) == 20);
        check(AndroidServices.recordingSeconds(true, 512 * 1024) == 10);
        check(AndroidServices.recordingSeconds(true, 64 * 1024) == 1);
        check(AndroidServices.recordingSeconds(true, 64 * 1024 - 1) == 0);
        providerVideo();
        System.out.println("PASS: original movie keys across direct reads, staged encodes and changed budgets, excluding camera");
        orderedBudget();
        System.out.println("PASS: one-read movie staging and ordered picker acknowledgement, cancellation and timeout");
        bounds(AndroidServices.videoBudget(true, 713109));
        check("video/mp4".equals(AndroidServices.videoName("Demo.M4V")));
        check("video/quicktime".equals(AndroidServices.videoName("Demo.mov")));
        check("video/webm".equals(AndroidServices.videoName("Demo.weBm")));
        check(AndroidServices.videoName("Demo.mov.txt") == null);
        check(AndroidServices.class.getDeclaredMethod("nativeMedia", long.class, int.class, byte[].class, String.class).getReturnType() == void.class);
        for (String type : new String[]{null, "text/plain", "application/pdf", "video/other", "image/svg+xml"}) {
            check(AndroidServices.mediaMime(type, true) == null);
        }
        for (boolean files : new boolean[]{true, false}) {
            check("image/jpeg".equals(AndroidServices.mediaMime("image/png", files)));
            check("video/quicktime".equals(AndroidServices.mediaMime("video/mov", files)));
            check("video/mp4".equals(AndroidServices.mediaMime(" VIDEO/X-M4V ", files)));
            check("video/mp4".equals(AndroidServices.mediaMime("video/mp4; codecs=avc1", files)));
            check("video/mp4".equals(AndroidServices.mediaMime("video/mp4;jcode-source=deadbeef", files)));
            check("video/webm".equals(AndroidServices.mediaMime("video/webm", files)));
        }
        bounds(64 * 1024);
        bounds(16 * 1024 * 1024);
        check(AndroidServices.readBounded(new ByteArrayInputStream(new byte[0]), 64 * 1024, () -> true).length == 0);
        ByteArrayInputStream stream = new ByteArrayInputStream(new byte[128 * 1024]);
        try {
            AndroidServices.readBounded(stream, 128 * 1024, () -> stream.available() == 128 * 1024);
            throw new AssertionError("Canceled read returned data");
        } catch (InterruptedIOException expected) { check(stream.available() > 0); }
        sheetTiming();
        sheetLayout();
        sheetWorker();
        encoding();
        System.out.println("PASS: video bitrate, geometry, duration and soundtrack budgets");
        System.out.println("PASS: picker JNI signatures, MIME routing, empty files, size bounds and cancellation");
        System.out.println("PASS: video sheet timing, layout, limits and timeout");
    }
}
