package org.jcode.mobile;

import java.io.ByteArrayInputStream;
import java.io.InterruptedIOException;
import java.util.Arrays;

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

    public static void main(String[] args) throws Exception {
        check(AndroidServices.class.getMethod("pick", long.class, int.class, int.class, boolean.class).getReturnType() == boolean.class);
        check(AndroidServices.class.getMethod("pick", long.class, int.class, int.class, boolean.class, int.class).getReturnType() == boolean.class);
        check(AndroidServices.videoBudget(false, 0) == 16 * 1024 * 1024);
        check(AndroidServices.videoBudget(true, Integer.MAX_VALUE) == 1024 * 1024);
        check(AndroidServices.videoBudget(true, -1) == 0);
        check(AndroidServices.videoBudget(true, 713109) == 713109);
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
        System.out.println("PASS: picker JNI signatures, MIME routing, empty files, size bounds and cancellation");
    }
}
