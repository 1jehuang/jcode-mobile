package org.jcode.mobile;

import android.media.Image;
import android.media.MediaCodec;
import android.media.MediaCodecInfo;
import android.media.MediaExtractor;
import android.media.MediaFormat;
import android.media.MediaMuxer;
import android.os.Looper;
import java.io.DataInputStream;
import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.io.InterruptedIOException;
import java.nio.ByteBuffer;
import java.util.function.BooleanSupplier;

/** Off-UI fallback for an oversized, privately staged movie. Never trim a
 * recording or drop its soundtrack to fit. Unsupported inputs stay rejected. */
final class VideoTranscode {
    static final int MIN_BYTES = 64 * 1024;
    static final int MAX_BYTES = 16 * 1024 * 1024;
    private static final int YUV = MediaCodecInfo.CodecCapabilities.COLOR_FormatYUV420Flexible;
    private static final int EOS = MediaCodec.BUFFER_FLAG_END_OF_STREAM;
    private static final VideoWorker WORKER = new VideoWorker("jcode-video-encode");
    private static final int TIMEOUT_MS = 60_000;
    private static final long MAX_DURATION_US = 300_000_000L;
    private final BooleanSupplier current;
    private final long deadline = System.nanoTime() + TIMEOUT_MS * 1_000_000L;
    private final int limit;
    private final MediaExtractor source = new MediaExtractor();
    private MediaFormat video, audio;
    private int videoIndex = -1, audioIndex = -1, rotation;
    private long duration, audioDuration, audioBytes;

    private VideoTranscode(int limit, BooleanSupplier current) {
        this.limit = limit;
        this.current = current;
    }

    static byte[] fit(File input, int limit, BooleanSupplier current) throws IOException {
        if (limit < MIN_BYTES || limit > MAX_BYTES || !current.getAsBoolean()
                || Looper.myLooper() == Looper.getMainLooper()) return null;
        byte[] result = WORKER.run(() -> {
            VideoTranscode job = new VideoTranscode(limit, current);
            try (FileInputStream stream = new FileInputStream(input)) {
                job.source.setDataSource(stream.getFD());
                return job.prepare(input.getParentFile());
            } finally { job.source.release(); }
        }, TIMEOUT_MS, limit);
        if (!current.getAsBoolean()) throw new InterruptedIOException("Picker canceled");
        return result;
    }

    private byte[] prepare(File cache) throws IOException {
        inspect();
        for (int margin : new int[]{90, 70}) {
            check();
            Plan plan = Plan.forClip(video.getInteger(MediaFormat.KEY_WIDTH),
                    video.getInteger(MediaFormat.KEY_HEIGHT), duration, limit, audioBytes, margin);
            if (plan == null) return null;
            File output = File.createTempFile("encoded-", ".mp4", cache);
            try {
                byte[] clip = encode(output, plan);
                if (clip != null) return clip;
            } catch (Overflow tooLarge) { /* Retry once, sharing the same deadline. */ }
            finally { output.delete(); }
        }
        return null;
    }

    static final class Plan {
        final int width, height, fps, bps;
        private Plan(int width, int height, int fps, int bps) {
            this.width = width; this.height = height; this.fps = fps; this.bps = bps;
        }

        // Use actual packet bytes, not an optional provider bitrate. A short
        // clip can retain substantially more detail than a maximum-length one.
        static Plan forClip(int w, int h, long us, int bytes, long sound, int percent) {
            if (!VideoSheet.canDecode(w, h) || ((w | h) & 1) != 0 || us <= 0 || us > MAX_DURATION_US
                    || bytes < MIN_BYTES || bytes > MAX_BYTES || sound < 0 || sound >= bytes - 8192
                    || percent < 1 || percent > 90) return null;
            long available = (bytes - sound - 8192) * percent / 100;
            int rate = (int)Math.min(4_000_000, available * 8_000_000L / us);
            if (rate < 100_000) return null;
            int edge = rate >= 1_000_000 ? 1280 : rate >= 500_000 ? 768 : 480;
            if (percent < 90) edge = Math.min(edge, 768);
            double scale = Math.min(1, edge / (double)Math.max(w, h));
            int width = Math.min(w / 16, (int)Math.round(w * scale / 16)) * 16;
            int height = Math.min(h / 16, (int)Math.round(h * scale / 16)) * 16;
            if (width < 64 || height < 64) return null;
            return new Plan(width, height, rate >= 1_000_000 ? 30 : rate >= 500_000 ? 20 : 15, rate);
        }
    }

    private void check() throws InterruptedIOException {
        if (!current.getAsBoolean() || Thread.currentThread().isInterrupted() || deadline - System.nanoTime() <= 0)
            throw new InterruptedIOException("Video preparation canceled or timed out");
    }

    // Stock Camera2 can record AMR even for an AVC MP4. Preserve the exact
    // packets rather than requiring AAC or turning the recording into silence.
    static boolean canRemuxAudio(String mime) {
        return MediaFormat.MIMETYPE_AUDIO_AAC.equals(mime)
                || MediaFormat.MIMETYPE_AUDIO_AMR_NB.equals(mime)
                || MediaFormat.MIMETYPE_AUDIO_AMR_WB.equals(mime);
    }

    private void inspect() throws IOException {
        check();
        if (source.getTrackCount() > 8) throw new IOException("Too many tracks");
        for (int i = 0; i < source.getTrackCount(); i++) {
            MediaFormat format = source.getTrackFormat(i);
            String mime = format.getString(MediaFormat.KEY_MIME);
            if (mime == null) throw new IOException("Missing media type");
            if (mime.startsWith("video/")) {
                if (video != null) throw new IOException("Multiple video tracks");
                videoIndex = i; video = format;
            } else if (mime.startsWith("audio/")) {
                if (audio != null || !canRemuxAudio(mime)) throw new IOException("Cannot preserve audio");
                audioIndex = i; audio = format;
            }
        }
        if (video == null) throw new IOException("Missing video");
        duration = video.getLong(MediaFormat.KEY_DURATION);
        if (duration <= 0 || duration > MAX_DURATION_US) throw new IOException("Unsupported duration");
        if (video.containsKey(MediaFormat.KEY_MAX_INPUT_SIZE)
                && video.getInteger(MediaFormat.KEY_MAX_INPUT_SIZE) > MAX_BYTES)
            throw new IOException("Video packet too large");
        if (video.containsKey(MediaFormat.KEY_COLOR_TRANSFER)) {
            int transfer = video.getInteger(MediaFormat.KEY_COLOR_TRANSFER);
            if (transfer == MediaFormat.COLOR_TRANSFER_ST2084 || transfer == MediaFormat.COLOR_TRANSFER_HLG)
                throw new IOException("Unsupported HDR conversion");
        }
        if (video.containsKey(MediaFormat.KEY_ROTATION)) rotation = video.getInteger(MediaFormat.KEY_ROTATION);
        video.setInteger(MediaFormat.KEY_ROTATION, 0); // Copy coded planes, set orientation on the MP4 instead.
        video.setInteger(MediaFormat.KEY_COLOR_FORMAT, YUV);
        if (audio != null) {
            audioDuration = audio.getLong(MediaFormat.KEY_DURATION);
            if (audioDuration <= 0 || audioDuration > MAX_DURATION_US) throw new IOException("Unsupported soundtrack");
            audioBytes = audioPackets(null, -1);
            if (audioBytes == 0) throw new IOException("Empty soundtrack");
        }
    }

    // The first pass measures the soundtrack. The second remuxes exactly those samples.
    private long audioPackets(MediaMuxer muxer, int track) throws IOException {
        ByteBuffer packet = ByteBuffer.allocateDirect(64 * 1024);
        MediaCodec.BufferInfo info = new MediaCodec.BufferInfo();
        source.selectTrack(audioIndex);
        long total = 0;
        int packets = 0;
        try {
            source.seekTo(0, MediaExtractor.SEEK_TO_PREVIOUS_SYNC);
            do {
                check();
                packet.clear();
                int size = source.readSampleData(packet, 0);
                if (size < 0) break;
                if (size == 0 || size > packet.capacity() || (total += size) > limit || ++packets > 60_000)
                    throw new IOException("Invalid audio size");
                if (muxer != null) {
                    info.set(0, size, source.getSampleTime(), 0);
                    muxer.writeSampleData(track, packet, info);
                }
            } while (source.advance());
        } finally { source.unselectTrack(audioIndex); }
        return total;
    }

    private static final class Overflow extends IOException {
        private static final long serialVersionUID = 1L;
    }

    private final class Writer {
        final MediaCodec encoder;
        final MediaMuxer muxer;
        final MediaCodec.BufferInfo packet = new MediaCodec.BufferInfo();
        int track = -1, sound = -1;
        long bytes = audioBytes, last = -1;

        Writer(MediaCodec encoder, MediaMuxer muxer) { this.encoder = encoder; this.muxer = muxer; }

        void drain(boolean finish) throws IOException {
            while (true) {
                check();
                int slot = encoder.dequeueOutputBuffer(packet, finish ? 5_000 : 0);
                if (slot == MediaCodec.INFO_TRY_AGAIN_LATER) {
                    if (!finish) return;
                } else if (slot == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                    track = muxer.addTrack(encoder.getOutputFormat());
                    if (audio != null) sound = muxer.addTrack(audio);
                    muxer.setOrientationHint(rotation);
                    muxer.start();
                } else if (slot >= 0) {
                    try {
                        if (packet.size > 0 && (packet.flags & MediaCodec.BUFFER_FLAG_CODEC_CONFIG) == 0) {
                            if ((bytes += packet.size) > limit) throw new Overflow();
                            muxer.writeSampleData(track, encoder.getOutputBuffer(slot), packet);
                            last = packet.presentationTimeUs;
                        }
                        if ((packet.flags & EOS) != 0) return;
                    } finally { encoder.releaseOutputBuffer(slot, false); }
                }
            }
        }

        int input() throws IOException {
            for (;;) {
                drain(false);
                int index = encoder.dequeueInputBuffer(2_000);
                if (index >= 0) return index;
            }
        }
    }

    private byte[] encode(File file, Plan plan) throws IOException {
        MediaCodec decoder = null, encoder = null;
        MediaMuxer muxer = null;
        try {
            MediaFormat output = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_AVC, plan.width, plan.height);
            output.setInteger(MediaFormat.KEY_COLOR_FORMAT, YUV);
            output.setInteger(MediaFormat.KEY_FRAME_RATE, plan.fps);
            output.setInteger(MediaFormat.KEY_BIT_RATE, plan.bps);
            output.setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 2);
            encoder = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_VIDEO_AVC);
            // VBR codecs can silently raise a small requested bitrate to a
            // resolution-dependent quality floor larger than the entire draft.
            int cbr = MediaCodecInfo.EncoderCapabilities.BITRATE_MODE_CBR;
            if (encoder.getCodecInfo().getCapabilitiesForType(MediaFormat.MIMETYPE_VIDEO_AVC)
                    .getEncoderCapabilities().isBitrateModeSupported(cbr)) {
                output.setInteger(MediaFormat.KEY_BITRATE_MODE, cbr);
            }
            encoder.configure(output, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE);
            decoder = MediaCodec.createDecoderByType(video.getString(MediaFormat.KEY_MIME));
            decoder.configure(video, null, null, 0);
            encoder.start(); decoder.start();
            muxer = new MediaMuxer(file.getAbsolutePath(), MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4);
            Writer writer = new Writer(encoder, muxer);
            source.selectTrack(videoIndex);
            try {
                source.seekTo(0, MediaExtractor.SEEK_TO_PREVIOUS_SYNC);
                convert(decoder, writer, plan);
            } finally { source.unselectTrack(videoIndex); }
            if (audio != null && audioPackets(muxer, writer.sound) != audioBytes) throw new IOException("Incomplete soundtrack");
            muxer.stop();
        } finally {
            try { if (decoder != null) decoder.release(); }
            finally {
                try { if (encoder != null) encoder.release(); }
                finally { if (muxer != null) muxer.release(); }
            }
        }
        check();
        long size = file.length();
        if (size <= 0 || size > limit) return null;
        byte[] clip = new byte[(int)size];
        try (DataInputStream input = new DataInputStream(new FileInputStream(file))) {
            input.readFully(clip);
            if (input.read() != -1) throw new IOException("Movie size changed");
        }
        validate(clip);
        return clip;
    }

    static boolean covers(long expected, long actual) {
        return expected > 0 && expected <= MAX_DURATION_US && actual > 0
                && actual >= expected - 100_000 && actual <= expected + 100_000;
    }

    // A successful stop and a track count alone don't prove the MP4 contains
    // the tail of the recording. Check both playback timelines after muxing.
    private void validate(byte[] bytes) throws IOException {
        MediaExtractor movie = new MediaExtractor();
        // Read the exact bytes the player will get. Sharing an FD with the
        // extractor and then reading it can skip the start of the movie.
        try (AttachmentVideo.Source input = new AttachmentVideo.Source(bytes)) {
            movie.setDataSource(input);
            if (movie.getTrackCount() != (audio == null ? 1 : 2)) throw new IOException("Missing tracks");
            MediaFormat picture = movie.getTrackFormat(0);
            int angle = picture.containsKey(MediaFormat.KEY_ROTATION) ? picture.getInteger(MediaFormat.KEY_ROTATION) : 0;
            if (angle != rotation || !MediaFormat.MIMETYPE_VIDEO_AVC.equals(picture.getString(MediaFormat.KEY_MIME))
                    || !covers(duration, picture.getLong(MediaFormat.KEY_DURATION)))
                throw new IOException("Incomplete movie");
            if (audio != null) {
                MediaFormat sound = movie.getTrackFormat(1);
                if (!audio.getString(MediaFormat.KEY_MIME).equals(sound.getString(MediaFormat.KEY_MIME))
                        || !covers(audioDuration, sound.getLong(MediaFormat.KEY_DURATION)))
                    throw new IOException("Incomplete soundtrack");
            }
        } finally { movie.release(); }
        check();
    }

    private void convert(MediaCodec decoder, Writer writer, Plan plan) throws IOException {
        VideoPlanes planes = new VideoPlanes();
        MediaCodec.BufferInfo frame = new MediaCodec.BufferInfo();
        boolean end = false;
        long last = -1, bucket = -1;
        for (;;) {
            check();
            boolean fed = false;
            if (!end) {
                int in = decoder.dequeueInputBuffer(0);
                if (in >= 0) {
                    int size = source.readSampleData(decoder.getInputBuffer(in), 0);
                    if (size < 0) {
                        decoder.queueInputBuffer(in, 0, 0, 0, EOS);
                        end = true;
                    } else {
                        decoder.queueInputBuffer(in, 0, size, source.getSampleTime(), 0);
                        source.advance();
                    }
                    fed = true;
                }
            }
            int slot = decoder.dequeueOutputBuffer(frame, fed ? 0 : 2_000);
            if (slot < 0) continue;
            try {
                long time = frame.presentationTimeUs;
                if (time > duration + 100_000) throw new IOException("Invalid video timestamp");
                // Select one source frame per output interval. Basing each
                // interval on the previous frame would halve jittery 30 fps.
                long interval = (time + 1000) * plan.fps / 1_000_000;
                if (frame.size > 0 && time >= 0 && interval > bucket) {
                    int input = writer.input();
                    try (Image src = decoder.getOutputImage(slot); Image dst = writer.encoder.getInputImage(input)) {
                        if (src == null || dst == null) throw new IOException("No flexible YUV access");
                        planes.copy(src, dst);
                    }
                    writer.encoder.queueInputBuffer(input, 0, plan.width * plan.height * 3 / 2, time, 0);
                    bucket = interval;
                    last = time;
                }
                if ((frame.flags & EOS) != 0) break;
            } finally { decoder.releaseOutputBuffer(slot, false); }
        }
        if (last < 0 || last + 150_000 < duration) throw new IOException("Incomplete decoded video");
        int eos = writer.input();
        writer.encoder.queueInputBuffer(eos, 0, 0, duration, EOS);
        writer.drain(true);
        if (writer.last < last) throw new IOException("Incomplete encoded video");
    }
}
