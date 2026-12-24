package org.jcode.mobile;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.InterruptedIOException;
import java.io.OutputStream;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.security.DigestInputStream;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.function.BooleanSupplier;

/** Read a provider once. Keep the original when it fits, otherwise finish
 * copying it into private, bounded scratch before starting any codec. */
final class VideoInput {
    static final int MAX_SOURCE_BYTES = 256 * 1024 * 1024;
    final String mime;
    final byte[] bytes;
    private final String sourceKey;

    private VideoInput(String mime, byte[] bytes, MessageDigest source) {
        this.mime = mime;
        this.bytes = bytes;
        sourceKey = source == null ? null : Long.toHexString(ByteBuffer.wrap(source.digest()).getLong());
    }

    // Private nativeMedia label only. Never change the MIME of the video itself.
    String callbackMime() { return sourceKey == null ? mime : mime + ";jcode-source=" + sourceKey; }

    // MediaStore can report video/mp4 for .mov. Only trust the QuickTime
    // major brand in a complete file type box, never a compatible brand.
    private static boolean quickTime(byte[] bytes) {
        if (bytes.length < 16) return false;
        int size = ByteBuffer.wrap(bytes).getInt();
        return size >= 16 && size <= bytes.length
                && "ftypqt  ".equals(new String(bytes, 4, 8, StandardCharsets.US_ASCII));
    }

    interface Encoder {
        byte[] fit(File staged, int share, BooleanSupplier current) throws IOException;
    }

    // Takes ownership of the stream. Don't hold a provider open for the encode
    // or try to reopen a non-seekable URI to recover the original prefix.
    static VideoInput read(File cache, String mime, int limit, int selectionsLeft,
            boolean camera, BooleanSupplier current, InputStream stream) throws IOException {
        return read(cache, mime, limit, selectionsLeft, camera, current, stream, VideoTranscode::fit);
    }

    static VideoInput read(File cache, String mime, int limit, int selectionsLeft, boolean camera,
            BooleanSupplier current, InputStream stream, Encoder encoder) throws IOException {
        File staged = null;
        MessageDigest source = null;
        try {
            int share = limit / Math.max(1, selectionsLeft);
            try (InputStream provider = stream) {
                if (provider == null) throw new IOException("Unreadable document");
                if (limit <= 0 || limit > VideoTranscode.MAX_BYTES) return null;
                // MediaMuxer output can change between picks. Hash the provider
                // across both copies, including the single-byte oversize probe.
                InputStream in = provider;
                if (!camera) {
                    source = MessageDigest.getInstance("SHA-256");
                    in = new DigestInputStream(provider, source);
                }
                ByteArrayOutputStream original = new ByteArrayOutputStream();
                int extra = copy(in, original, limit, current);
                if (extra < 0) {
                    byte[] bytes = original.toByteArray();
                    if (!camera && "video/mp4".equals(mime) && quickTime(bytes)) mime = "video/quicktime";
                    return new VideoInput(mime, bytes, source);
                }
                if (share < VideoTranscode.MIN_BYTES || cache == null) return null;
                staged = File.createTempFile("video-input-", ".tmp", cache);
                try (FileOutputStream out = new FileOutputStream(staged)) {
                    original.writeTo(out);
                    out.write(extra);
                    if (copy(in, out, MAX_SOURCE_BYTES - limit - 1, current) >= 0) return null;
                }
            }
            byte[] fitted = encoder.fit(staged, share, current);
            return fitted == null ? null : new VideoInput("video/mp4", fitted, source);
        } catch (NoSuchAlgorithmException unavailable) {
            throw new IOException(unavailable);
        } finally { if (staged != null) staged.delete(); }
    }

    // Read at most one extra byte, and return that byte or -1 for EOF.
    static int copy(InputStream in, OutputStream out, int remaining, BooleanSupplier current) throws IOException {
        byte[] buffer = new byte[64 * 1024];
        while (current.getAsBoolean() && !Thread.currentThread().isInterrupted()) {
            if (remaining == 0) return in.read();
            int n = in.read(buffer, 0, Math.min(remaining, buffer.length));
            if (n < 0) return -1;
            if (n == 0) throw new IOException("Stalled document stream");
            out.write(buffer, 0, n);
            remaining -= n;
        }
        throw new InterruptedIOException("Picker canceled");
    }
}
