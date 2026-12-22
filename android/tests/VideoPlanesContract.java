package org.jcode.mobile;

import java.nio.ByteBuffer;
import java.util.Arrays;
import org.jcode.mobile.VideoPlanes.Plane;

/** Host JVM only. From the repository root, with a temporary classes directory:
 * javac --release 8 -cp "$ANDROID_JAR" -sourcepath android/app/src/main/java -d "$CLASSES" android/tests/VideoPlanesContract.java
 * java -cp "$CLASSES" org.jcode.mobile.VideoPlanesContract
 */
public final class VideoPlanesContract {
    private static final VideoPlanes VIDEO = new VideoPlanes();

    private static void check(boolean ok) { if (!ok) throw new AssertionError(); }

    private static void reject(Runnable test) {
        try { test.run(); }
        catch (IllegalArgumentException expected) { return; }
        throw new AssertionError("Invalid YUV layout accepted");
    }

    private static Plane luma(ByteBuffer bytes, int w, int h) {
        return new Plane(bytes, w, 1, false, w, h, 0, 0, w, h);
    }

    private static void exactCrop() {
        // Direct, read-only source ends exactly at the last pixel. Both buffers have offsets.
        ByteBuffer raw = ByteBuffer.allocateDirect(90);
        raw.position(7);
        ByteBuffer source = raw.slice();
        for (int i = 0; i < source.capacity(); i++) source.put(i, (byte)(i * 17));
        source.position(3);
        source.limit(3 + 5 * 11 + 8);
        ByteBuffer input = source.asReadOnlyBuffer();
        byte[] bytes = new byte[112];
        Arrays.fill(bytes, (byte)0xa5);
        ByteBuffer target = ByteBuffer.wrap(bytes, 2, 8 * 13);
        byte[] expected = bytes.clone();
        for (int y = 2; y < 6; y++) for (int x = 2; x < 8; x++) {
            expected[2 + y * 13 + x] = input.get(3 + y * 11 + x);
        }
        VIDEO.copyPlane(new Plane(input, 11, 1, false, 8, 6, 2, 2, 8, 6),
                new Plane(target, 13, 1, false, 10, 8, 2, 2, 8, 6));
        check(Arrays.equals(bytes, expected));
        check(input.position() == 3 && input.limit() == 66 && target.position() == 2 && target.limit() == 106);
        input.limit(input.limit() - 1);
        reject(() -> new Plane(input, 11, 1, false, 8, 6, 2, 2, 8, 6));
    }

    private static void interleaved() {
        // VU to UV. Crop (2,2) on each side means (1,1) in chroma coordinates.
        byte[] src = new byte[3 + 4 * 13 + 10];
        for (int y = 0; y < 4; y++) for (int x = 0; x < 4; x++) {
            int i = 3 + (y + 1) * 13 + (x + 1) * 2;
            src[i] = (byte)(13 + 6 * y + 3 * x);
            src[i + 1] = (byte)(201 + 9 * y + 2 * x);
        }
        byte[] original = src.clone();
        ByteBuffer dst = ByteBuffer.allocateDirect(2 + 2 * 9 + 6);
        byte[] expected = new byte[dst.capacity()];
        Arrays.fill(expected, (byte)0x5a);
        dst.put(expected);
        for (int channel = 0; channel < 2; channel++) {
            ByteBuffer from = ByteBuffer.wrap(src, 4 - channel, 4 * 13 + 9);
            ByteBuffer to = dst.duplicate();
            to.position(2 + channel);
            to.limit(to.position() + 2 * 9 + 5);
            VIDEO.copyPlane(new Plane(from, 13, 2, true, 10, 10, 2, 2, 10, 10),
                    new Plane(to, 9, 2, true, 6, 6, 2, 2, 6, 6));
            for (int y = 0; y < 2; y++) for (int x = 0; x < 2; x++) {
                int i = 2 + (y + 1) * 9 + (x + 1) * 2 + channel;
                expected[i] = (byte)(channel == 0 ? 207 + 18 * y + 4 * x : 18 + 12 * y + 6 * x);
            }
            // Check after each channel, including the sibling samples and all row padding.
            for (int i = 0; i < expected.length; i++) check(dst.get(i) == expected[i]);
            check(Arrays.equals(src, original));
        }
    }

    private static void reference(int sw, int sh, int dw, int dh, int inStep, int outStep) {
        byte[] src = new byte[(sw * sh - 1) * inStep + 1];
        for (int i = 0; i < sw * sh; i++) src[i * inStep] = (byte)(i * 71 + i * i * 47);
        byte[] dst = new byte[(dw * dh - 1) * outStep + 1];
        Arrays.fill(dst, (byte)77);
        VIDEO.copyPlane(new Plane(ByteBuffer.wrap(src), sw * inStep, inStep, true, 2 * sw, 2 * sh, 0, 0, 2 * sw, 2 * sh),
                new Plane(ByteBuffer.wrap(dst), dw * outStep, outStep, true, 2 * dw, 2 * dh, 0, 0, 2 * dw, 2 * dh));
        for (int y = 0; y < dh; y++) for (int x = 0; x < dw; x++) {
            double u = (x + 0.5) * sw / dw - 0.5, v = (y + 0.5) * sh / dh - 0.5;
            int x0 = (int)u, y0 = (int)v, x1 = Math.min(sw - 1, x0 + 1), y1 = Math.min(sh - 1, y0 + 1);
            double fx = u - x0, fy = v - y0;
            double a = (1 - fx) * (src[(y0 * sw + x0) * inStep] & 255) + fx * (src[(y0 * sw + x1) * inStep] & 255);
            double b = (1 - fx) * (src[(y1 * sw + x0) * inStep] & 255) + fx * (src[(y1 * sw + x1) * inStep] & 255);
            double value = (1 - fy) * a + fy * b;
            int i = (y * dw + x) * outStep;
            // 0.5 for output rounding, under 0.125 for the two 11-bit weight approximations.
            check(Math.abs((dst[i] & 255) - value) <= 0.625);
            if (outStep == 2 && i + 1 < dst.length) check(dst[i + 1] == 77);
        }
    }

    private static void bounds() {
        ByteBuffer b = ByteBuffer.allocate(4098 * 2);
        for (int[] crop : new int[][]{{-2,0,4,4}, {0,-2,4,4}, {0,0,10,4}, {0,0,4,10}, {0,0,0,4},
                {0,4,4,2}, {1,0,5,4}, {0,1,4,5}, {0,0,3,4}, {0,0,4,3}}) {
            reject(() -> new Plane(b, 8, 1, true, 8, 8, crop[0], crop[1], crop[2], crop[3]));
        }
        for (int edge : new int[]{-2, 0, 1, 3, 4098, Integer.MAX_VALUE}) {
            reject(() -> luma(b, edge, 2));
            reject(() -> luma(b, 2, edge));
        }
        reject(() -> new Plane(b, 8, 1, false, 7, 8, 0, 0, 2, 2));
        reject(() -> new Plane(b, 4096, 1, false, 4096, 3074, 0, 0, 2, 2));
        reject(() -> new Plane(b, 3, 1, false, 4, 4, 0, 0, 4, 4));
        reject(() -> new Plane(b, 3, 2, true, 4, 4, 0, 0, 4, 4));
        reject(() -> new Plane(b, Integer.MAX_VALUE, 1, false, 4, 4, 0, 2, 4, 4));
        reject(() -> new Plane(b, 8, 2, false, 4, 4, 0, 0, 4, 4));
        reject(() -> new Plane(b, 8, 3, true, 4, 4, 0, 0, 4, 4));
        reject(() -> new Plane(b, 8, 0, true, 4, 4, 0, 0, 4, 4));
        reject(() -> VIDEO.copyPlane(luma(b, 4, 4), luma(b.asReadOnlyBuffer(), 2, 2)));
        reject(() -> VIDEO.copyPlane(luma(b, 4, 4), luma(b, 6, 2)));
        reject(() -> VIDEO.copyPlane(luma(b, 4, 4), luma(b, 2, 6)));
        byte[] max = new byte[4096 * 3072];
        Arrays.fill(max, (byte)255);
        VIDEO.copyPlane(luma(ByteBuffer.wrap(max), 4096, 3072), luma(b, 2, 2));
        check(b.getInt(0) == -1);
    }

    public static void main(String[] args) {
        exactCrop();
        interleaved();
        for (int in = 1; in <= 2; in++) for (int out = 1; out <= 2; out++) {
            for (int w = 1; w <= 13; w++) for (int h = 1; h <= 9; h++) reference(13, 9, w, h, in, out);
            reference(12, 9, 8, 6, in, out); // 1080p to 720p
            reference(12, 9, 4, 3, in, out); // 2160p to 720p
            reference(12, 9, 12, 3, in, out);
            reference(2048, 1, 2047, 1, in, out);
            reference(1, 2048, 1, 2047, in, out);
        }
        bounds();
        System.out.println("PASS: YUV crop, padding, offsets, chroma interleaving, centered scaling and bounds");
    }
}
