package org.jcode.mobile;

import android.graphics.ImageFormat;
import android.graphics.Rect;
import android.media.Image;
import java.nio.ByteBuffer;

/** One per codec thread. Scratch is bounded by a row, never a frame. */
final class VideoPlanes {
    private static final int SIDE = 4096;
    private final byte[] upper = new byte[SIDE], lower = new byte[SIDE], output = new byte[SIDE];
    private final int[] column = new int[SIDE], weight = new int[SIDE];

    void copy(Image from, Image to) {
        Plane[] src = planes(from), dst = planes(to);
        for (int i = 0; i < 3; i++) copyPlane(src[i], dst[i]);
    }

    private static Plane[] planes(Image image) {
        if (image == null || image.getFormat() != ImageFormat.YUV_420_888) {
            throw new IllegalArgumentException("Expected YUV_420_888");
        }
        Image.Plane[] planes = image.getPlanes();
        Rect crop = image.getCropRect();
        if (crop == null || planes == null || planes.length != 3 || planes[0] == null ||
                planes[1] == null || planes[2] == null ||
                planes[1].getPixelStride() != planes[2].getPixelStride() ||
                planes[1].getRowStride() != planes[2].getRowStride()) {
            throw new IllegalArgumentException("Invalid YUV planes");
        }
        int width = image.getWidth(), height = image.getHeight();
        Plane[] result = new Plane[3];
        for (int i = 0; i < 3; i++) {
            Image.Plane p = planes[i];
            result[i] = new Plane(p.getBuffer(), p.getRowStride(), p.getPixelStride(), i != 0,
                    width, height, crop.left, crop.top, crop.right, crop.bottom);
        }
        return result;
    }

    static final class Plane {
        final ByteBuffer bytes;
        final int width, height, start, row, step, span;

        Plane(ByteBuffer buffer, int row, int step, boolean chroma, int codedWidth, int codedHeight,
                int left, int top, int right, int bottom) {
            // All coordinates are luma pixels. Reject half chroma cells rather than shifting color.
            if (codedWidth <= 0 || codedHeight <= 0 || codedWidth > SIDE || codedHeight > SIDE ||
                    codedWidth * codedHeight > SIDE * 3072 || left < 0 || top < 0 || right <= left ||
                    bottom <= top || right > codedWidth || bottom > codedHeight ||
                    ((codedWidth | codedHeight | left | top | right | bottom) & 1) != 0) {
                throw new IllegalArgumentException("Invalid YUV crop or dimensions");
            }
            int shift = chroma ? 1 : 0;
            if (buffer == null || (step != 1 && !(chroma && step == 2)) ||
                    row < (codedWidth >> shift) * step) {
                throw new IllegalArgumentException("Invalid YUV stride");
            }
            width = (right - left) >> shift;
            height = (bottom - top) >> shift;
            this.row = row;
            this.step = step;
            // No padding (or sibling chroma byte) is guaranteed after the final sample.
            span = (width - 1) * step + 1;
            long offset = buffer.position() + (long)(top >> shift) * row + (left >> shift) * step;
            if (offset + (height - 1L) * row + span > buffer.limit()) {
                throw new IllegalArgumentException("Truncated YUV plane");
            }
            start = (int)offset;
            bytes = buffer.duplicate();
        }

        void read(int y, byte[] line) {
            bytes.position(start + y * row);
            bytes.get(line, 0, span);
        }
    }

    // Eleven fractional bits per axis leave room for an unsigned 8-bit sample in an int.
    private static final int BITS = 11, ONE = 1 << BITS;

    private static int fraction(int numerator, int denominator) {
        return ((numerator % denominator) * ONE + denominator / 2) / denominator;
    }

    void copyPlane(Plane src, Plane dst) {
        if (dst.width > src.width || dst.height > src.height || dst.bytes.isReadOnly()) {
            throw new IllegalArgumentException("Invalid YUV destination");
        }
        // Odd integer ratios (including 1:1 and 2160p to 720p) land on whole source pixels.
        int dx = src.width / dst.width, dy = src.height / dst.height;
        boolean whole = dx % 2 == 1 && dy % 2 == 1 && dx * dst.width == src.width && dy * dst.height == src.height;
        boolean twoThirds = 2 * src.width == 3 * dst.width && 2 * src.height == 3 * dst.height;
        // Map destination pixel centers to source centers. Downscaling keeps both taps in bounds.
        if (!whole && !twoThirds) for (int x = 0; x < dst.width; x++) {
            int n = (2 * x + 1) * src.width - dst.width;
            column[x] = n / (2 * dst.width) * src.step;
            weight[x] = fraction(n, 2 * dst.width);
        }
        for (int y = 0; y < dst.height; y++) {
            // U and V may be offset views of the same bytes, in either order.
            if (dst.step == 2) dst.read(y, output);
            if (whole && dx == 1 && src.step == 1 && dst.step == 1) {
                src.read(y * dy + dy / 2, output);
            } else if (whole) {
                src.read(y * dy + dy / 2, upper);
                for (int i = dx / 2 * src.step, x = 0; x < dst.span; i += dx * src.step, x += dst.step) {
                    output[x] = upper[i];
                }
            } else if (twoThirds) {
                scaleTwoThirds(src, dst, y);
            } else {
                int n = (2 * y + 1) * src.height - dst.height;
                int row = n / (2 * dst.height), fy = fraction(n, 2 * dst.height);
                src.read(row, upper);
                if (fy != 0) src.read(row + 1, lower);
                int next = src.width == dst.width ? 0 : src.step;
                for (int x = 0; x < dst.width; x++) {
                    int i = column[x], j = i + next, fx = weight[x];
                    int a = (upper[i] & 255) * (ONE - fx) + (upper[j] & 255) * fx;
                    int b = (lower[i] & 255) * (ONE - fx) + (lower[j] & 255) * fx;
                    output[x * dst.step] = (byte)((a * (ONE - fy) + b * fy + ONE * ONE / 2) >> (2 * BITS));
                }
            }
            dst.bytes.position(dst.start + y * dst.row);
            dst.bytes.put(output, 0, dst.span);
        }
    }

    // 1080p to 720p: each pair of centers falls at 1/4 and 1 3/4. The same bilinear
    // weights reduce to 3:1 on each axis, sharing the middle row and column.
    private void scaleTwoThirds(Plane src, Plane dst, int y) {
        int base = y / 2 * 3, step = src.step;
        if ((y & 1) == 0) src.read(base + 1, lower);
        src.read(base + (y & 1) * 2, upper);
        for (int i = 0, x = 0; x < dst.span; i += 3 * step, x += 2 * dst.step) {
            int left = 3 * (upper[i] & 255) + (lower[i] & 255);
            int mid = 3 * (upper[i + step] & 255) + (lower[i + step] & 255);
            int right = 3 * (upper[i + 2 * step] & 255) + (lower[i + 2 * step] & 255);
            output[x] = (byte)((3 * left + mid + 8) >> 4);
            output[x + dst.step] = (byte)((3 * right + mid + 8) >> 4);
        }
    }
}
