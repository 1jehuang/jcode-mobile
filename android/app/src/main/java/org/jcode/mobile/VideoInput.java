package org.jcode.mobile;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.InterruptedIOException;
import java.io.OutputStream;
import java.util.function.BooleanSupplier;

/** Read a provider once. Keep the original when it fits, otherwise finish
 * copying it into private, bounded scratch before starting any codec. */
final class VideoInput {
    static final int MAX_SOURCE_BYTES = 256 * 1024 * 1024;
    final String mime;
    final byte[] bytes;

    private VideoInput(String mime, byte[] bytes) { this.mime = mime; this.bytes = bytes; }

    // Takes ownership of the stream. Don't hold a provider open for the encode
    // or try to reopen a non-seekable URI to recover the original prefix.
    static VideoInput read(File cache, String mime, int limit, int selectionsLeft,
            BooleanSupplier current, InputStream stream) throws IOException {
        File staged = null;
        try {
            int share = limit / Math.max(1, selectionsLeft);
            try (InputStream in = stream) {
                if (in == null) throw new IOException("Unreadable document");
                if (limit <= 0 || limit > VideoTranscode.MAX_BYTES) return null;
                ByteArrayOutputStream original = new ByteArrayOutputStream();
                int extra = copy(in, original, limit, current);
                if (extra < 0) return new VideoInput(mime, original.toByteArray());
                if (share < VideoTranscode.MIN_BYTES || cache == null) return null;
                staged = File.createTempFile("video-input-", ".tmp", cache);
                try (FileOutputStream out = new FileOutputStream(staged)) {
                    original.writeTo(out);
                    out.write(extra);
                    if (copy(in, out, MAX_SOURCE_BYTES - limit - 1, current) >= 0) return null;
                }
            }
            byte[] fitted = VideoTranscode.fit(staged, share, current);
            return fitted == null ? null : new VideoInput("video/mp4", fitted);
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
