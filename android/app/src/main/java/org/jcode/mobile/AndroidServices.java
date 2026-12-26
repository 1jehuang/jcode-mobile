package org.jcode.mobile;

import android.Manifest;
import android.app.*;
import android.content.*;
import android.content.pm.*;
import android.content.res.Configuration;
import android.content.res.TypedArray;
import android.database.Cursor;
import android.database.MatrixCursor;
import android.database.ContentObserver;
import android.graphics.*;
import android.media.*;
import android.net.ConnectivityManager;
import android.net.Network;
import android.net.Uri;
import android.os.*;
import android.provider.*;
import android.service.notification.StatusBarNotification;
import android.view.HapticFeedbackConstants;
import org.json.*;
import java.io.*;
import java.util.*;
import java.util.concurrent.*;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.BooleanSupplier;
import java.security.KeyStore;
import javax.crypto.Cipher;
import javax.crypto.KeyGenerator;
import javax.crypto.SecretKey;
import javax.crypto.spec.GCMParameterSpec;
import android.security.keystore.KeyGenParameterSpec;
import android.security.keystore.KeyProperties;
import android.util.AtomicFile;
import android.widget.ImageButton;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

/** Platform services only. All application widgets and rendering remain in GPUI. */
public final class AndroidServices {
    private final Activity activity;
    private static final int MIC = 4302, NOTIFICATIONS = 4303;
    private static final int MAX_BYTES = 12 * 1024 * 1024;
    private static final int SYNC_PHOTO_BYTES = 240 * 1024;
    private static final int MAX_VIDEO_BYTES = VideoTranscode.MAX_BYTES;
    private static final int SYNC_BYTES = 1024 * 1024;
    private static final int MAX_FILE_BYTES = 64 * 1024;
    // Keep in sync with crate::media::Source.
    private static final int CAMERA = 0, LIBRARY = 1, FILES = 2;
    private volatile boolean picking;
    private volatile long mediaRequest;
    private int mediaResultCode = -1;
    private volatile boolean mediaLocal;
    private volatile PickBatch mediaBatch;
    private int mediaLimit, mediaSource, videoBytes;
    private AlertDialog cameraModes;
    private Uri cameraUri;
    private File cameraFile;
    private AudioRecord recorder;
    private final AtomicReference<AttachmentVideo> video = new AtomicReference<>();
    private volatile boolean foreground;
    private final NetworkPath networkPath = new NetworkPath();
    private boolean observingSettings;
    private final ContentObserver animationSettings = new ContentObserver(new Handler(Looper.getMainLooper())) {
        @Override public void onChange(boolean selfChange) {
            if (foreground) nativeSettingsChanged();
        }
    };
    private static final Object ACCOUNT_LOCK = new Object();
    private static final String ACCOUNT_KEY = "jcode.accounts.aes-gcm.v1";
    private static final int MAX_ACCOUNT = 1024 * 1024;
    private final InlineHtmlPicker htmlPicker;
    private final InlineHtml previews;
    private final InlineHtmlSurfaces surfaces;
    public AndroidServices(Activity activity) {
        this.activity = activity;
        htmlPicker = new InlineHtmlPicker(activity);
        previews = new InlineHtml(activity, htmlPicker, this::nativeHtmlFrame);
        surfaces = new InlineHtmlSurfaces(activity, htmlPicker, AndroidServices::nativeHtmlSurface);
        nativeInit();
    }
    private native void nativeHtmlFrame(long request, byte[] png);
    private static native void nativeHtmlSurface(long id, int kind, float x, float y);
    public boolean supportsInlineHtml(String unused) { return InlineHtml.available(); }
    public boolean inlineHtml(String payload) { return previews.open(payload); }
    public boolean inlineHtmlSurfaces(String json) { return surfaces.update(json); }
    private native void nativeInit();
    private native void nativeMedia(long request, int status, byte[] data, String mimeOrName);
    private native void nativeResume(String url);
    private static native void nativeNetworkUnavailable(boolean unavailable);
    private native void nativeSettingsChanged();
    private native void nativeReply(String session, String text);

    private boolean ui(Callable<Boolean> action) {
        if (activity.isFinishing() || activity.isDestroyed()) return false;
        if (Looper.myLooper() == Looper.getMainLooper()) {
            try { return action.call(); } catch (Exception e) { android.util.Log.w("jcode", "Platform service failed: " + e.getClass().getSimpleName()); return false; }
        }
        FutureTask<Boolean> task = new FutureTask<>(action);
        activity.runOnUiThread(task);
        try { return task.get(5, TimeUnit.SECONDS); }
        catch (Exception e) { task.cancel(false); android.util.Log.w("jcode", "Platform service failed: " + e.getClass().getSimpleName()); return false; }
    }
    public void onResume(Intent intent) {
        foreground = true;
        previews.setPaused(false);
        surfaces.setPaused(false);
        TurnKeepAliveService.checkLease(activity);
        observeSettings();
        networkPath.start(activity);
        // Handle SEND before RemoteInput or data deep links. Rejected payloads
        // must never fall through into an attacker-supplied auto-send URL.
        if (intent != null && Intent.ACTION_SEND.equals(intent.getAction())) {
            nativeResume(IncomingShare.consume(intent));
            return;
        }
        Bundle reply = intent == null ? null : RemoteInput.getResultsFromIntent(intent);
        if (reply != null && reply.getCharSequence("reply") != null && intent.getData() != null) {
            nativeReply(intent.getData().getLastPathSegment(), reply.getCharSequence("reply").toString());
            nativeResume(null);
            intent.setClipData(null);
        } else nativeResume(intent != null && intent.getData() != null ? intent.getDataString() : null);
        // Consume launch/new Intents exactly once, not every foreground transition.
        if (intent != null) intent.setData(null);
    }
    public void onPause() {
        foreground = false;
        networkPath.stop();
        previews.setPaused(true);
        surfaces.setPaused(true);
        closeVideo(); stopObservingSettings(); audioStop();
    }
    public void onDestroy() { foreground = false; TurnKeepAliveService.cancel(activity);
        networkPath.stop();
        closeVideo();
        surfaces.closeAll();
        previews.closeAll();
        stopObservingSettings(); audioStop();
        if (picking) finishMedia(mediaRequest, 2);
        else cleanupCamera();
    }
    public boolean keepAlive(String busy) {
        if (!"true".equals(busy) && !"false".equals(busy)) return false;
        return ui(() -> TurnKeepAliveService.update(activity, "true".equals(busy), foreground));
    }
    public void onConfigurationChanged() { nativeSettingsChanged(); }
    public void onRequestPermissionsResult(int request) {
        // Refresh only, never ask again here. A denied notification must not
        // cause an automatic permission-request loop.
        if (request == NOTIFICATIONS) nativeSettingsChanged();
    }
    private void observeSettings() {
        if (observingSettings) return;
        try {
            activity.getContentResolver().registerContentObserver(
                    Settings.Global.getUriFor(Settings.Global.ANIMATOR_DURATION_SCALE), false, animationSettings);
            observingSettings = true;
        } catch (RuntimeException error) {
            android.util.Log.w("jcode", "Animation settings observer unavailable: " + error.getClass().getSimpleName());
        }
    }
    private void stopObservingSettings() {
        if (!observingSettings) return;
        activity.getContentResolver().unregisterContentObserver(animationSettings);
        observingSettings = false;
    }

    // Lifecycle and callbacks share the main looper. The registered callback
    // holds only this static helper and the application service, not an Activity.
    private static final class NetworkPath {
        private static final long HANDOFF_GRACE_MS = 100;
        private final Handler main = new Handler(Looper.getMainLooper());
        private ConnectivityManager manager;
        private ConnectivityManager.NetworkCallback callback;
        private Network current;
        private final Runnable lost = () -> {
            if (current == null) return;
            // A replacement may already be active even if its onAvailable
            // isn't queued yet. Recheck outside the network callback.
            try { current = manager.getActiveNetwork(); }
            catch (RuntimeException unavailable) { return; } // Unknown is not offline.
            if (current == null) nativeNetworkUnavailable(true);
        };

        void start(Context context) {
            if (callback != null) return; // onNewIntent can also call onResume.
            try {
                manager = context.getApplicationContext().getSystemService(ConnectivityManager.class);
                if (manager == null) { nativeNetworkUnavailable(false); return; }
                ConnectivityManager.NetworkCallback next = new ConnectivityManager.NetworkCallback() {
                    @Override public void onAvailable(Network network) {
                        if (callback != this) return;
                        main.removeCallbacks(lost);
                        if (current == null) nativeNetworkUnavailable(false);
                        current = network;
                    }
                    @Override public void onLost(Network network) {
                        // Android can still return the lost network for several
                        // milliseconds. Let the snapshot settle or a handoff cancel it.
                        if (callback == this && network.equals(current)) main.postDelayed(lost, HANDOFF_GRACE_MS);
                    }
                };
                manager.registerDefaultNetworkCallback(next, main);
                callback = next;
                // No initial callback is guaranteed when starting offline.
                current = manager.getActiveNetwork();
                nativeNetworkUnavailable(current == null);
            } catch (RuntimeException unavailable) {
                stop();
                nativeNetworkUnavailable(false); // Unknown is not offline.
            }
        }

        void stop() {
            if (callback == null) return;
            ConnectivityManager.NetworkCallback old = callback;
            callback = null;
            current = null;
            main.removeCallbacks(lost);
            try { manager.unregisterNetworkCallback(old); }
            catch (RuntimeException ignored) { /* Late callbacks are fenced by identity. */ }
        }
    }

    public boolean shareText(String text) {
        return ui(() -> {
            Intent send = new Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, text);
            activity.startActivity(Intent.createChooser(send, "Share")); return true;
        });
    }
    public boolean selectText(String text) {
        return ui(() -> {
            TextView view = new TextView(activity);
            view.setText(text);
            view.setTextSize(16);
            view.setTextIsSelectable(true);
            view.setTypeface(android.graphics.Typeface.MONOSPACE);
            int padding = (int)(20 * activity.getResources().getDisplayMetrics().density);
            view.setPadding(padding, padding, padding, padding);
            ScrollView scroll = new ScrollView(activity);
            scroll.addView(view);
            new AlertDialog.Builder(activity).setTitle("Select text").setView(scroll).setPositiveButton("Done", (dialog, which) -> dialog.dismiss()).show();
            return true;
        });
    }

    private AtomicFile accountFile() throws IOException {
        File directory = activity.getNoBackupFilesDir();
        if (directory == null || !directory.isDirectory()) throw new IOException("Private encrypted account storage is unavailable");
        return new AtomicFile(new File(directory, "accounts.aesgcm"));
    }
    private SecretKey accountKey(boolean create) throws Exception {
        KeyStore store = KeyStore.getInstance("AndroidKeyStore");
        store.load(null);
        if (store.containsAlias(ACCOUNT_KEY)) return ((KeyStore.SecretKeyEntry)store.getEntry(ACCOUNT_KEY, null)).getSecretKey();
        if (!create) throw new java.security.KeyStoreException("Account encryption key is missing");
        KeyGenerator generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore");
        generator.init(new KeyGenParameterSpec.Builder(ACCOUNT_KEY, KeyProperties.PURPOSE_ENCRYPT | KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM).setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setRandomizedEncryptionRequired(true).setKeySize(256).build());
        return generator.generateKey();
    }
    private byte[] accountAad() { return (activity.getPackageName() + ":accounts:v1").getBytes(java.nio.charset.StandardCharsets.UTF_8); }
    private static File signOutMarker(AtomicFile file) {
        return new File(file.getBaseFile().getParentFile(), "accounts.signed-out");
    }
    public byte[] accountRead() throws Exception {
        return readAccount(false);
    }
    private byte[] readAccount(boolean verifyingWrite) throws Exception {
        synchronized (ACCOUNT_LOCK) {
            AtomicFile file = accountFile();
            // A blocked or interrupted clear must never reactivate an old account.
            if (!verifyingWrite && !java.nio.file.Files.notExists(signOutMarker(file).toPath())) return null;
            if (!file.getBaseFile().exists() && !new File(file.getBaseFile().getPath() + ".bak").exists()) return null;
            byte[] blob;
            try (FileInputStream in = file.openRead(); ByteArrayOutputStream out = new ByteArrayOutputStream()) {
                byte[] buffer = new byte[4096];
                for (int n; (n = in.read(buffer)) != -1;) {
                    if (out.size() + n > MAX_ACCOUNT + 64) throw new IOException("Encrypted account data exceeds limit");
                    out.write(buffer, 0, n);
                }
                blob = out.toByteArray();
            }
            if (blob.length < 29 || blob[0] != 1) throw new IOException("Invalid encrypted account format");
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.DECRYPT_MODE, accountKey(false), new GCMParameterSpec(128, Arrays.copyOfRange(blob, 1, 13)));
            cipher.updateAAD(accountAad());
            return cipher.doFinal(blob, 13, blob.length - 13);
        }
    }
    public void accountWrite(byte[] plain) throws Exception {
        if (plain == null || plain.length == 0 || plain.length > MAX_ACCOUNT) throw new IOException("Invalid account data size");
        synchronized (ACCOUNT_LOCK) {
            Cipher cipher = Cipher.getInstance("AES/GCM/NoPadding");
            cipher.init(Cipher.ENCRYPT_MODE, accountKey(true));
            cipher.updateAAD(accountAad());
            byte[] encrypted = cipher.doFinal(plain), iv = cipher.getIV();
            if (iv.length != 12) throw new java.security.GeneralSecurityException("Unsupported GCM nonce length");
            AtomicFile file = accountFile();
            FileOutputStream out = null;
            try {
                out = file.startWrite();
                out.write(1); out.write(iv); out.write(encrypted);
                out.getFD().sync();
                file.finishWrite(out);
                out = null;
                if (!Arrays.equals(readAccount(true), plain)) throw new IOException("Encrypted account write verification failed");
                java.nio.file.Files.deleteIfExists(signOutMarker(file).toPath());
            } catch (Exception error) { if (out != null) file.failWrite(out); throw error; }
        }
    }
    public void accountClear() throws Exception {
        new Handler(Looper.getMainLooper()).post(() -> TurnKeepAliveService.cancel(activity));
        synchronized (ACCOUNT_LOCK) {
            // Attempt all three actions even when the filesystem or Keystore
            // is unavailable. The empty marker is independent of the AES key.
            try {
                AtomicFile file = accountFile();
                try {
                    signOutMarker(file).createNewFile();
                } finally {
                    file.delete();
                    if (file.getBaseFile().exists() || new File(file.getBaseFile().getPath() + ".bak").exists()) throw new IOException("Cannot remove encrypted account data");
                }
            } finally {
                KeyStore store = KeyStore.getInstance("AndroidKeyStore"); store.load(null);
                if (store.containsAlias(ACCOUNT_KEY)) store.deleteEntry(ACCOUNT_KEY);
                if (store.containsAlias(ACCOUNT_KEY)) throw new java.security.KeyStoreException("Cannot remove account encryption key");
            }
        }
    }
    public boolean openUrl(String url) {
        return ui(() -> {
            Uri uri = Uri.parse(url);
            String scheme = uri.getScheme();
            if (!"https".equalsIgnoreCase(scheme) && !"http".equalsIgnoreCase(scheme)) return false;
            activity.startActivity(new Intent(Intent.ACTION_VIEW, uri)); return true;
        });
    }
    public void haptic(int kind) {
        activity.runOnUiThread(() -> {
            int value;
            if (Build.VERSION.SDK_INT >= 30 && kind >= 4) value = kind == 4 ? HapticFeedbackConstants.CONFIRM : HapticFeedbackConstants.REJECT;
            else value = kind == 3 ? HapticFeedbackConstants.CLOCK_TICK : kind <= 1 ? HapticFeedbackConstants.KEYBOARD_TAP : HapticFeedbackConstants.LONG_PRESS;
            activity.getWindow().getDecorView().performHapticFeedback(value);
        });
    }
    public float fontScale() { return activity.getResources().getConfiguration().fontScale; }
    public boolean isLight() { return (activity.getResources().getConfiguration().uiMode & Configuration.UI_MODE_NIGHT_MASK) != Configuration.UI_MODE_NIGHT_YES; }
    public boolean reduceMotion() { return Settings.Global.getFloat(activity.getContentResolver(), Settings.Global.ANIMATOR_DURATION_SCALE, 1f) == 0f; }

    // Rust passes a private JNI copy of a validated clip from its send worker.
    public byte[] videoSheet(byte[] bytes) {
        if (bytes == null || bytes.length == 0 || bytes.length > MAX_VIDEO_BYTES
                || Build.VERSION.SDK_INT < 27 || Looper.myLooper() == Looper.getMainLooper()) return null;
        return VideoSheet.make(bytes);
    }

    public boolean playVideo(byte[] bytes) {
        if (!foreground || bytes == null || bytes.length == 0 || bytes.length > MAX_VIDEO_BYTES) return false;
        // Reserve before posting. Neither a second tap nor a late callback can
        // open another dialog or dismiss the next session's player.
        AttachmentVideo next = new AttachmentVideo(bytes);
        if (!video.compareAndSet(null, next)) return true;
        activity.runOnUiThread(() -> {
            if (video.get() != next) return;
            if (!foreground || activity.isFinishing() || activity.isDestroyed()) { closeVideo(); return; }
            next.show(activity, () -> video.compareAndSet(next, null));
        });
        return true;
    }
    public void closeVideo() {
        AttachmentVideo current = video.getAndSet(null);
        if (current != null) activity.runOnUiThread(current::close);
    }

    public boolean pick(long request, int source, int limit, boolean local) {
        return pick(request, source, limit, local, local ? SYNC_BYTES : MAX_VIDEO_BYTES);
    }
    static int videoBudget(boolean local, int remaining) {
        return local ? Math.max(0, Math.min(remaining, SYNC_BYTES)) : MAX_VIDEO_BYTES;
    }
    static int recordingSeconds(boolean local, int remaining) {
        int room = videoBudget(local, remaining);
        if (room < VideoTranscode.MIN_BYTES) return 0;
        return local ? Math.max(1, room * 20 / SYNC_BYTES) : 90;
    }
    public boolean pick(long request, int source, int limit, boolean local, int remaining) {
        return ui(() -> {
            if (picking || limit <= 0 || (source != CAMERA && source != LIBRARY && source != FILES)) return false;
            mediaSource = source;
            mediaLimit = Math.max(1, Math.min(limit, 4));
            mediaRequest = request;
            mediaLocal = local;
            videoBytes = videoBudget(local, remaining);
            picking = true;
            try {
                if (source == CAMERA) {
                    chooseCapture(request);
                } else {
                    Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT).setType("*/*").addCategory(Intent.CATEGORY_OPENABLE);
                    if (source == LIBRARY) intent.putExtra(Intent.EXTRA_MIME_TYPES,
                            new String[]{"image/*", "video/mp4", "video/x-m4v", "video/quicktime", "video/mov", "video/webm"});
                    intent.putExtra(Intent.EXTRA_ALLOW_MULTIPLE, mediaLimit > 1);
                    launchPicker(intent);
                }
                return true;
            } catch (IOException | RuntimeException e) {
                mediaResultCode = -1; picking = false; cleanupCamera();
                android.util.Log.w("jcode", "Picker launch failed: " + e.getClass().getSimpleName());
                return false;
            }
        });
    }
    private void launchPicker(Intent intent) {
        // Reserve an activity-result range distinct from permission codes.
        mediaResultCode = 0x4000 | (int)(mediaRequest & 0x3fff);
        activity.startActivityForResult(intent, mediaResultCode);
    }
    private void chooseCapture(long request) throws IOException {
        PackageManager pm = activity.getPackageManager();
        boolean photo = new Intent(MediaStore.ACTION_IMAGE_CAPTURE).resolveActivity(pm) != null;
        boolean video = recordingSeconds(mediaLocal, videoBytes) > 0
                && new Intent(MediaStore.ACTION_VIDEO_CAPTURE).resolveActivity(pm) != null;
        if (!photo && !video) throw new ActivityNotFoundException();
        if (!photo || !video) { launchCamera(video); return; }

        // A chooser merging two capture intents can expose both grants. Choose
        // the mode first, then create and grant exactly one private output.
        AlertDialog.Builder dialog = new AlertDialog.Builder(activity);
        LinearLayout modes = new LinearLayout(dialog.getContext());
        addCaptureMode(modes, request, false);
        addCaptureMode(modes, request, true);
        cameraModes = dialog.setView(modes).setOnCancelListener(ignored -> finishMedia(request, 2)).show();
    }
    private void addCaptureMode(LinearLayout modes, long request, boolean video) {
        ImageButton button = new ImageButton(modes.getContext(), null, android.R.attr.borderlessButtonStyle);
        button.setContentDescription(video ? "Record video" : "Take photo");
        button.setImageResource(video ? android.R.drawable.presence_video_online : android.R.drawable.ic_menu_camera);
        TypedArray theme = modes.getContext().obtainStyledAttributes(new int[]{android.R.attr.colorControlNormal});
        try { button.setImageTintList(theme.getColorStateList(0)); }
        finally { theme.recycle(); }
        button.setScaleType(ImageButton.ScaleType.FIT_CENTER);
        float density = modes.getResources().getDisplayMetrics().density;
        int pad = Math.round(20 * density);
        button.setPadding(pad, pad, pad, pad);
        modes.addView(button, new LinearLayout.LayoutParams(0, Math.round(76 * density), 1));
        button.setOnClickListener(ignored -> {
            if (!currentMedia(request) || cameraModes == null) return;
            cameraModes.dismiss(); cameraModes = null;
            try { launchCamera(video); }
            catch (IOException | RuntimeException e) { finishMedia(request, 3); }
        });
    }
    private void launchCamera(boolean video) throws IOException {
        launchPicker(prepareCameraOutput(video));
        android.util.Log.i("jcode", "Camera capture launched with private granted output");
    }
    private Intent prepareCameraOutput(boolean video) throws IOException {
        int seconds = recordingSeconds(mediaLocal, videoBytes);
        if (video && seconds == 0) throw new IOException("No room for video");
        // IS_PENDING MediaStore rows are owner-only, even with a URI grant:
        // external camera apps cannot write them. Keep captures private on all
        // API versions and grant only this non-exported provider's exact URI.
        File cache = activity.getCacheDir();
        if (cache == null) throw new IOException("Camera cache unavailable");
        File directory = new File(cache, "camera");
        if (!directory.isDirectory() && !directory.mkdirs()) throw new IOException("Camera cache unavailable");
        cameraFile = File.createTempFile("camera-", video ? ".mp4" : ".jpg", directory);
        cameraUri = new Uri.Builder().scheme("content").authority(activity.getPackageName() + ".attachments").appendPath(cameraFile.getName()).build();
        Intent intent = new Intent(video ? MediaStore.ACTION_VIDEO_CAPTURE : MediaStore.ACTION_IMAGE_CAPTURE);
        intent.putExtra(MediaStore.EXTRA_OUTPUT, cameraUri);
        if (video) {
            // This is room for a raw camera file, not the upload budget.
            // Camera apps can ignore either hint. Enforce actual byte caps
            // when staging, encoding and admitting the result into the draft.
            intent.putExtra(MediaStore.EXTRA_DURATION_LIMIT, seconds);
            intent.putExtra(MediaStore.EXTRA_SIZE_LIMIT, mediaLocal ? 64L * 1024 * 1024 : VideoInput.MAX_SOURCE_BYTES);
        }
        intent.setClipData(ClipData.newRawUri("camera", cameraUri));
        intent.addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION | Intent.FLAG_GRANT_READ_URI_PERMISSION);
        return intent;
    }
    private void cleanupCamera() {
        if (cameraModes != null) { cameraModes.dismiss(); cameraModes = null; }
        Uri uri = cameraUri; cameraUri = null;
        File file = cameraFile; cameraFile = null;
        if (uri != null) {
            try { activity.revokeUriPermission(uri, Intent.FLAG_GRANT_WRITE_URI_PERMISSION | Intent.FLAG_GRANT_READ_URI_PERMISSION); }
            catch (RuntimeException e) { android.util.Log.w("jcode", "Camera grant cleanup failed: " + e.getClass().getSimpleName()); }
        }
        if (file != null && file.exists() && !file.delete()) android.util.Log.w("jcode", "Camera temporary file cleanup failed");
    }
    private boolean currentMedia(long request) { return picking && mediaRequest == request; }

    // Only a multi-item computer draft shares a byte allowance. GPUI knows
    // which items actually entered the owning tab, including a parked tab.
    // Never wait on the activity or GPUI thread, or reuse an old pick's reply.
    static final class PickBatch {
        private final long request;
        private final ArrayBlockingQueue<Integer> room = new ArrayBlockingQueue<>(1);

        PickBatch(long request) { this.request = request; }
        void advance(long id, int remaining) {
            if (id == request) room.offer(videoBudget(true, remaining));
        }
        void cancel() { room.offer(-1); }
        int next(long timeoutMs) {
            try {
                Integer bytes = room.poll(timeoutMs, TimeUnit.MILLISECONDS);
                return bytes == null ? -1 : bytes;
            } catch (InterruptedException canceled) { Thread.currentThread().interrupt(); return -1; }
        }
    }
    public void advancePick(long request, int remaining) {
        PickBatch batch = mediaBatch;
        if (batch != null) batch.advance(request, remaining);
    }

    // Activity thread only. Never let cleanup from a canceled provider read
    // revoke the grant or release the picker belonging to a newer request.
    private void finishMedia(long request, int status) {
        if (!currentMedia(request)) return;
        picking = false;
        if (mediaBatch != null) { mediaBatch.cancel(); mediaBatch = null; }
        mediaResultCode = -1;
        cleanupCamera();
        nativeMedia(request, status, null, null);
    }
    public void cancelMedia(long request) {
        activity.runOnUiThread(() -> {
            if (!currentMedia(request)) return;
            int code = mediaResultCode;
            finishMedia(request, 2);
            if (code >= 0) {
                try { activity.finishActivity(code); }
                catch (RuntimeException ignored) { /* Late activity results are fenced too. */ }
            }
        });
    }
    public boolean onActivityResult(int requestCode, int result, Intent data) {
        if (htmlPicker.result(requestCode, result, data)) return true;
        if (!picking || mediaResultCode < 0 || requestCode != mediaResultCode) return false;
        mediaResultCode = -1; // Ignore duplicate replies while decoding.
        final long request = mediaRequest;
        final boolean camera = cameraUri != null;
        final boolean files = mediaSource == FILES;
        final int maxVideo = videoBytes;
        if (camera) android.util.Log.i("jcode", "Camera activity result=" + result + ", outputBytes=" + (cameraFile == null ? 0 : cameraFile.length()));
        if (result != Activity.RESULT_OK) { finishMedia(request, 2); return true; }
        ArrayList<Uri> uris = new ArrayList<>();
        boolean overflow = false;
        if (cameraUri != null) uris.add(cameraUri);
        else if (data != null && data.getClipData() != null) {
            ClipData clip = data.getClipData();
            // A repeated provider result must not crowd a different clip out
            // of the available slots. Bound work on untrusted picker results.
            int i = 0;
            for (; i < Math.min(32, clip.getItemCount()); i++) {
                Uri uri = clip.getItemAt(i).getUri();
                if (uris.contains(uri)) continue;
                if (uris.size() == mediaLimit) break;
                uris.add(uri);
            }
            overflow = i < clip.getItemCount();
        } else if (data != null && data.getData() != null) uris.add(data.getData());
        final boolean skipped = overflow;
        final PickBatch batch = mediaLocal && uris.size() > 1 ? new PickBatch(request) : null;
        mediaBatch = batch;
        new Thread(() -> {
            boolean failed = uris.isEmpty();
            for (int i = 0; i < uris.size(); i++) {
                int room = batch != null && i > 0 ? batch.next(30_000) : maxVideo;
                if (!currentMedia(request)) return;
                if (room < 0) {
                    activity.runOnUiThread(() -> finishMedia(request, 3));
                    return;
                }
                Uri uri = uris.get(i);
                int unreadable = files ? 10 : 6;
                try {
                    if (uri == null || !ContentResolver.SCHEME_CONTENT.equals(uri.getScheme())) throw new IOException("Invalid document");
                    String type = activity.getContentResolver().getType(uri);
                    String mime = mediaMime(type, files);
                    String name = null;
                    if (mime == null && (type == null || type.isEmpty() || "application/octet-stream".equals(type))) {
                        // Files providers often give a MOV the generic binary
                        // type. Route by display suffix, never by opening a path.
                        name = displayName(uri);
                        mime = videoName(name);
                    }
                    if ("image/jpeg".equals(mime)) {
                        unreadable = 6;
                        byte[] bytes = jpeg(uri);
                        if (!currentMedia(request)) return;
                        nativeMedia(request, 0, bytes, mime);
                        if (camera) android.util.Log.i("jcode", "Camera JPEG delivered to native media, bytes=" + bytes.length);
                    } else if (mime != null) {
                        unreadable = 5;
                        deliverVideo(request, uri, mime, camera, room, batch == null ? 1 : uris.size() - i);
                    } else if (files) {
                        deliverFile(request, uri, name != null ? name : displayName(uri));
                    } else {
                        unreadable = 5;
                        throw new IOException("Unsupported media type");
                    }
                }
                catch (Exception | OutOfMemoryError e) {
                    if (!currentMedia(request)) return;
                    failed = true;
                    nativeMedia(request, unreadable, null, null);
                    android.util.Log.w("jcode", "Cannot read media: " + e.getClass().getSimpleName());
                }
            }
            final boolean cameraFailed = failed;
            activity.runOnUiThread(() -> {
                if (!currentMedia(request)) return;
                // This notice isn't an item. Don't let it acknowledge the
                // first result before GPUI has checked that actual attachment.
                if (skipped) nativeMedia(request, 7, null, null);
                finishMedia(request, uris.isEmpty() ? 3 : 1);
                if (camera) android.util.Log.i("jcode", "Camera media completion=" + (cameraFailed ? "unavailable" : "done"));
            });
        }, "jcode-media").start();
        return true;
    }
    // Return the normalized output MIME, or null for a non-media document.
    // Keep image/* library support without treating e.g. an SVG file as a photo.
    static String mediaMime(String type, boolean files) {
        if (type == null) return null;
        int params = type.indexOf(';');
        String mime = (params < 0 ? type : type.substring(0, params)).trim().toLowerCase(Locale.ROOT);
        switch (mime) {
            case "video/x-m4v": return "video/mp4";
            case "video/mov": return "video/quicktime";
            case "video/mp4": case "video/quicktime": case "video/webm": return mime;
            case "image/jpeg": case "image/jpg": case "image/png": case "image/webp":
            case "image/gif": case "image/heif": case "image/heic": case "image/avif":
            case "image/bmp": case "image/x-ms-bmp": return "image/jpeg";
            default: return !files && mime.startsWith("image/") ? "image/jpeg" : null;
        }
    }
    static String videoName(String name) {
        String lower = name.toLowerCase(Locale.ROOT);
        if (lower.endsWith(".mp4") || lower.endsWith(".m4v")) return "video/mp4";
        if (lower.endsWith(".mov")) return "video/quicktime";
        if (lower.endsWith(".webm")) return "video/webm";
        return null;
    }
    private String displayName(Uri uri) {
        String[] columns = {OpenableColumns.DISPLAY_NAME};
        try (Cursor cursor = activity.getContentResolver().query(uri, columns, null, null, null)) {
            if (cursor != null && cursor.moveToFirst()) {
                String name = cursor.getString(cursor.getColumnIndexOrThrow(OpenableColumns.DISPLAY_NAME));
                if (name != null && !name.trim().isEmpty()) return name;
            }
        } catch (RuntimeException ignored) { /* Display names are optional. Never use the URI as a name. */ }
        return "attachment";
    }
    private void deliverVideo(long request, Uri uri, String mime, boolean camera, int maxVideo, int selectionsLeft) throws IOException {
        if (!currentMedia(request)) return;
        VideoInput clip = maxVideo <= 0 ? null : VideoInput.read(activity.getCacheDir(), mime,
                maxVideo, selectionsLeft, camera, () -> currentMedia(request), activity.getContentResolver().openInputStream(uri));
        if (!currentMedia(request)) return;
        if (clip == null) nativeMedia(request, 4, null, null);
        else if (clip.bytes.length == 0) nativeMedia(request, 5, null, null);
        else nativeMedia(request, 0, clip.bytes, clip.callbackMime());
    }
    private void deliverFile(long request, Uri uri, String name) throws IOException {
        if (!currentMedia(request)) return;
        byte[] bytes;
        try (InputStream in = activity.getContentResolver().openInputStream(uri)) {
            if (in == null) throw new IOException("Unreadable document");
            bytes = readBounded(in, MAX_FILE_BYTES, () -> currentMedia(request));
        }
        if (!currentMedia(request)) return;
        if (bytes == null) nativeMedia(request, 9, null, null);
        else nativeMedia(request, 8, bytes, name);
    }
    // Provider lengths and camera size hints are not authoritative. Probe
    // exactly one byte past the limit, and never retain an oversized payload.
    static byte[] readBounded(InputStream in, int limit, BooleanSupplier current) throws IOException {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        return VideoInput.copy(in, out, limit, current) < 0 ? out.toByteArray() : null;
    }
    private byte[] jpeg(Uri uri) throws IOException {
        final boolean local = mediaLocal;
        Bitmap bitmap;
        if (Build.VERSION.SDK_INT >= 28) {
            bitmap = ImageDecoder.decodeBitmap(ImageDecoder.createSource(activity.getContentResolver(), uri), (decoder, info, source) -> {
                int edge = Math.max(info.getSize().getWidth(), info.getSize().getHeight());
                if (edge > 2048) decoder.setTargetSampleSize((edge + 2047) / 2048);
                decoder.setAllocator(ImageDecoder.ALLOCATOR_SOFTWARE);
            });
        } else {
            BitmapFactory.Options options = new BitmapFactory.Options(); options.inJustDecodeBounds = true;
            try (InputStream in = activity.getContentResolver().openInputStream(uri)) { BitmapFactory.decodeStream(in, null, options); }
            if (options.outWidth <= 0 || options.outHeight <= 0) throw new IOException("Unreadable image");
            options.inSampleSize = Math.max(1, (Math.max(options.outWidth, options.outHeight) + 2047) / 2048);
            options.inJustDecodeBounds = false;
            try (InputStream in = activity.getContentResolver().openInputStream(uri)) { bitmap = BitmapFactory.decodeStream(in, null, options); }
            if (bitmap != null) {
                int orientation = 1;
                try (InputStream in = activity.getContentResolver().openInputStream(uri)) {
                    orientation = new android.media.ExifInterface(in).getAttributeInt(android.media.ExifInterface.TAG_ORIENTATION, 1);
                } catch (IOException ignored) { /* Legacy ExifInterface does not read PNG/WebP. */ }
                Matrix transform = new Matrix();
                switch (orientation) {
                    case 2: transform.setScale(-1, 1); break;
                    case 3: transform.setRotate(180); break;
                    case 4: transform.setScale(1, -1); break;
                    case 5: transform.setRotate(90); transform.postScale(-1, 1); break;
                    case 6: transform.setRotate(90); break;
                    case 7: transform.setRotate(-90); transform.postScale(-1, 1); break;
                    case 8: transform.setRotate(-90); break;
                    default: break;
                }
                if (!transform.isIdentity()) {
                    Bitmap upright = Bitmap.createBitmap(bitmap, 0, 0, bitmap.getWidth(), bitmap.getHeight(), transform, true);
                    if (upright != bitmap) bitmap.recycle();
                    bitmap = upright;
                }
            }
        }
        if (bitmap == null) throw new IOException("Unreadable image");
        // Match the iOS and paste budget on computer-sync drafts. Cloud
        // photos keep their higher resolution and independent byte limit.
        int edge = Math.max(bitmap.getWidth(), bitmap.getHeight());
        int maxSide = local ? 1440 : 2048;
        int maxBytes = local ? SYNC_PHOTO_BYTES : MAX_BYTES;
        int[] qualities = local ? new int[]{78, 58, 45} : new int[]{88, 78};
        try {
            if (edge > maxSide || bitmap.hasAlpha()) {
                int width = Math.max(1, bitmap.getWidth() * Math.min(maxSide, edge) / edge);
                int height = Math.max(1, bitmap.getHeight() * Math.min(maxSide, edge) / edge);
                Bitmap opaque = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888);
                Canvas canvas = new Canvas(opaque);
                canvas.drawColor(Color.WHITE);
                canvas.drawBitmap(bitmap, null, new Rect(0, 0, width, height), new Paint(Paint.FILTER_BITMAP_FLAG));
                bitmap.recycle();
                bitmap = opaque;
            }
            ByteArrayOutputStream bytes = new ByteArrayOutputStream();
            for (int pass = 0; pass < 6; pass++) {
                for (int quality : qualities) {
                    bytes.reset();
                    if (!bitmap.compress(Bitmap.CompressFormat.JPEG, quality, bytes) || bytes.size() == 0) throw new IOException("JPEG encoding failed");
                    if (bytes.size() <= maxBytes) return bytes.toByteArray();
                }
                Bitmap smaller = Bitmap.createScaledBitmap(bitmap, Math.max(1, bitmap.getWidth() * 3 / 4), Math.max(1, bitmap.getHeight() * 3 / 4), true);
                if (smaller == bitmap) break;
                bitmap.recycle();
                bitmap = smaller;
            }
            throw new IOException("Image exceeds attachment limit");
        } finally { bitmap.recycle(); }
    }

    public int audioStart() {
        if (activity.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            android.content.SharedPreferences prefs = activity.getSharedPreferences("permissions", Context.MODE_PRIVATE);
            if (prefs.getBoolean("microphone-requested", false) && !activity.shouldShowRequestPermissionRationale(Manifest.permission.RECORD_AUDIO)) return -2;
            boolean requested = ui(() -> {
                prefs.edit().putBoolean("microphone-requested", true).apply();
                activity.requestPermissions(new String[]{Manifest.permission.RECORD_AUDIO}, MIC); return true;
            });
            return requested ? 1 : -1;
        }
        synchronized (this) {
            if (recorder != null || !foreground) return -1;
            try {
                int min = AudioRecord.getMinBufferSize(16000, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT);
                if (min <= 0) return -1;
                recorder = new AudioRecord(MediaRecorder.AudioSource.VOICE_RECOGNITION, 16000, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, Math.max(min, 6400));
                if (recorder.getState() != AudioRecord.STATE_INITIALIZED) { audioStop(); return -1; }
                recorder.startRecording();
                if (recorder.getRecordingState() != AudioRecord.RECORDSTATE_RECORDING) { audioStop(); return -1; }
                return 0;
            } catch (RuntimeException e) { audioStop(); return -1; }
        }
    }
    public synchronized byte[] audioRead() throws IOException {
        if (recorder == null) throw new IOException("Microphone recording interrupted");
        byte[] bytes = new byte[1600];
        int n = recorder.read(bytes, 0, bytes.length, AudioRecord.READ_NON_BLOCKING);
        if (n < 0) throw new IOException("Microphone read failed: " + n);
        return Arrays.copyOf(bytes, n);
    }
    public synchronized void audioStop() {
        AudioRecord old = recorder; recorder = null;
        if (old != null) { try { old.stop(); } catch (RuntimeException ignored) {} old.release(); }
    }

    public boolean notificationPermission(String unused) {
        return ui(() -> {
            if (Build.VERSION.SDK_INT >= 33 && activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
                activity.requestPermissions(new String[]{Manifest.permission.POST_NOTIFICATIONS}, NOTIFICATIONS); return false;
            }
            return ((NotificationManager)activity.getSystemService(Context.NOTIFICATION_SERVICE)).areNotificationsEnabled();
        });
    }
    public boolean clearNotifications(String unused) {
        NotificationManager manager = (NotificationManager)activity.getSystemService(Context.NOTIFICATION_SERVICE);
        for (android.service.notification.StatusBarNotification notification : manager.getActiveNotifications()) {
            if ("turns".equals(notification.getTag())) manager.cancel("turns", notification.getId());
        }
        return true;
    }
    // Account-wide local agent notifications. Keep syncLive below for legacy callers.
    private static final String AGENT_CHILD_PREFIX = "agents.session.", AGENT_GROUP = "jcode.agents";
    private static final int MAX_AGENTS = 6, MAX_AGENT_JSON = 128 * 1024;
    private static final String[] AGENT_COLUMN_RULERS = {"■□□□", "□■□□", "□□■□", "□□□■"};
    private final Set<String> agentNotificationTags = new HashSet<>();
    private static long agentCount(JSONObject object, String key) throws JSONException {
        long value = object.getLong(key);
        if (value < 0 || value > 0xffffffffL) throw new JSONException("Invalid agent count");
        return value;
    }
    private static String agentText(JSONObject object, String key, int limit) {
        Object raw = object.opt(key);
        if (!(raw instanceof String)) return "";
        String value = ((String)raw).trim();
        return value.substring(0, Math.min(value.length(), limit));
    }
    private static int agentOrdinal(JSONObject position, String key) {
        // optInt would coerce strings and truncate fractions or oversized longs.
        Object raw = position.opt(key);
        if (!(raw instanceof Integer || raw instanceof Long)) return 0;
        long value = ((Number)raw).longValue();
        return value > 0 && value <= 65535 ? (int)value : 0;
    }
    private static String agentLocation(JSONObject item) {
        String origin = agentText(item, "origin", 128);
        JSONObject position = item.optJSONObject("position");
        if (position == null || "Cloud".equalsIgnoreCase(origin)) return origin;
        int display = agentOrdinal(position, "output"), workspace = agentOrdinal(position, "workspace");
        int column = agentOrdinal(position, "column"), row = agentOrdinal(position, "row");
        if (display == 0 || workspace == 0 || column == 0 || row == 0) return origin;
        String ruler = column <= AGENT_COLUMN_RULERS.length ? AGENT_COLUMN_RULERS[column - 1] + " " : "";
        return "W" + workspace + " D" + display + " · " + ruler + "C" + column + " R" + row
                + (origin.isEmpty() ? "" : " · " + origin);
    }
    private static String agentStatus(JSONObject item, String status) {
        String label = "waiting".equals(status) ? "Needs input" : "error".equals(status) ? "Failed" : "Running";
        long total = Math.max(0, Math.min(0xffffffffL, item.optLong("total", 0)));
        if (total == 0) return label;
        long done = Math.max(0, Math.min(total, item.optLong("done", 0)));
        long active = Math.max(0, Math.min(total - done, item.optLong("active", 0)));
        return label + " · " + done + "/" + total + " todos" + (active > 0 ? " (" + active + " active)" : "");
    }
    private static String agentHeadline(long running, long waiting, long errored) {
        ArrayList<String> parts = new ArrayList<>();
        if (waiting > 0) parts.add(waiting + (waiting == 1 ? " needs input" : " need input"));
        if (errored > 0) parts.add(errored + " failed");
        if (running > 0) parts.add(running + " running");
        return String.join(", ", parts);
    }
    private static boolean ownedAgentNotification(StatusBarNotification notification) {
        String tag = notification.getTag();
        return notification.getId() == 1 && ("agents".equals(tag) || (tag != null && tag.startsWith(AGENT_CHILD_PREFIX)));
    }
    private void cancelObsoleteAgents(NotificationManager manager, Set<String> keep, boolean keepSummary) {
        // notify() can enqueue asynchronously. Remember at most six attempted
        // child tags so a fast teardown also cancels rows not yet enumerated.
        Set<String> known = new HashSet<>(agentNotificationTags);
        for (StatusBarNotification notification : manager.getActiveNotifications()) {
            if (!ownedAgentNotification(notification)) continue;
            String tag = notification.getTag();
            if (!"agents".equals(tag)) known.add(tag);
        }
        for (String tag : known) if (!keep.contains(tag)) manager.cancel(tag, 1);
        agentNotificationTags.retainAll(keep);
        if (!keepSummary) manager.cancel("agents", 1);
    }
    private Notification.Builder agentNotification(Notification publicVersion, boolean summary) {
        return new Notification.Builder(activity, "jcode-agents")
                .setSmallIcon(android.R.drawable.stat_notify_sync).setOngoing(true).setOnlyAlertOnce(true)
                .setVisibility(Notification.VISIBILITY_PRIVATE).setPublicVersion(publicVersion)
                .setLocalOnly(true).setShowWhen(false).setSound(null).setDefaults(0)
                .setGroup(AGENT_GROUP).setGroupSummary(summary)
                // Mute both kinds, including first publication, without modifying channel settings.
                .setGroupAlertBehavior(summary ? Notification.GROUP_ALERT_CHILDREN : Notification.GROUP_ALERT_SUMMARY);
    }
    public boolean syncAgents(String json) {
        return ui(() -> {
            if (json == null || json.length() > MAX_AGENT_JSON) return false;
            JSONObject state = new JSONObject(json);
            long running = agentCount(state, "running"), waiting = agentCount(state, "waiting"), errored = agentCount(state, "errored");
            NotificationManager manager = (NotificationManager)activity.getSystemService(Context.NOTIFICATION_SERVICE);
            if (manager == null) return false;
            Set<String> keep = new HashSet<>();
            // Teardown is never gated by notification permission or channel availability.
            if (running + waiting + errored == 0) { cancelObsoleteAgents(manager, keep, false); return true; }
            JSONArray items = state.getJSONArray("items");
            LinkedHashMap<String, JSONObject> selected = new LinkedHashMap<>();
            for (int i = 0; i < Math.min(items.length(), MAX_AGENTS); i++) {
                JSONObject item = items.getJSONObject(i);
                String id = item.getString("id"), status = item.getString("state");
                if (id.isEmpty() || id.length() > 1024 || !("running".equals(status) || "waiting".equals(status) || "error".equals(status))) return false;
                String tag = AGENT_CHILD_PREFIX + Uri.encode(id);
                selected.put(tag, item); keep.add(tag);
            }
            // Remove stale private rows even when replacements cannot be published.
            cancelObsoleteAgents(manager, keep, true);
            if (!manager.areNotificationsEnabled()) { cancelObsoleteAgents(manager, Collections.emptySet(), false); return false; }
            NotificationChannel channel = new NotificationChannel("jcode-agents", "Active agents", NotificationManager.IMPORTANCE_LOW);
            channel.setShowBadge(false);
            manager.createNotificationChannel(channel);
            channel = manager.getNotificationChannel("jcode-agents");
            if (channel == null || channel.getImportance() == NotificationManager.IMPORTANCE_NONE) {
                cancelObsoleteAgents(manager, Collections.emptySet(), false); return false;
            }
            // No account title, session id, details, or session PendingIntent in the public fallback.
            Notification publicVersion = new Notification.Builder(activity, "jcode-agents")
                    .setSmallIcon(android.R.drawable.stat_notify_sync).setContentTitle("jcode agents")
                    .setContentText("Open Jcode to view agent activity").setVisibility(Notification.VISIBILITY_PUBLIC)
                    .setLocalOnly(true).setOnlyAlertOnce(true).setSound(null).setDefaults(0).build();
            int rank = 0;
            for (Map.Entry<String, JSONObject> entry : selected.entrySet()) {
                JSONObject item = entry.getValue();
                String id = item.getString("id"), status = item.getString("state");
                String title = agentText(item, "title", 256), plan = agentText(item, "plan", 256);
                if (title.isEmpty()) title = plan.isEmpty() ? "jcode" : plan;
                String location = agentLocation(item), detail = agentText(item, "detail", 512);
                ArrayList<String> lines = new ArrayList<>();
                lines.add(agentStatus(item, status));
                if (!location.isEmpty()) lines.add(location);
                if (!plan.isEmpty() && !plan.equals(title)) lines.add("Plan: " + plan);
                if (!detail.isEmpty() && !detail.equals(title) && !detail.equals(plan)) lines.add(detail);
                Intent open = new Intent(activity, activity.getClass()).setAction(Intent.ACTION_VIEW)
                        .setData(Uri.parse("jcode://session/" + Uri.encode(id)))
                        .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP | Intent.FLAG_ACTIVITY_CLEAR_TOP);
                // Full URI identity distinguishes sessions, including Java hash collisions.
                PendingIntent pending = PendingIntent.getActivity(activity, 4304, open, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
                Notification.Builder builder = agentNotification(publicVersion, false).setContentTitle(title)
                        .setContentText(String.join(" · ", lines))
                        .setStyle(new Notification.BigTextStyle().bigText(String.join("\n", lines))).setContentIntent(pending)
                        .setSortKey(String.format(Locale.ROOT, "%02d", rank++));
                long since = item.optLong("since", 0), now = System.currentTimeMillis();
                if (since > 0 && since <= now / 1000) builder.setWhen(since * 1000).setShowWhen(true).setUsesChronometer(true);
                agentNotificationTags.add(entry.getKey());
                manager.notify(entry.getKey(), 1, builder.build());
            }
            Intent open = new Intent(activity, activity.getClass()).setAction(Intent.ACTION_MAIN).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP);
            PendingIntent pending = PendingIntent.getActivity(activity, 4304, open, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
            String headline = agentHeadline(running, waiting, errored);
            Notification summary = agentNotification(publicVersion, true).setContentTitle("jcode agents").setContentText(headline)
                    .setStyle(new Notification.BigTextStyle().bigText(headline)).setContentIntent(pending).build();
            manager.notify("agents", 1, summary);
            return true;
        });
    }

    public boolean syncLive(String headline) {
        return ui(() -> {
            NotificationManager manager = (NotificationManager)activity.getSystemService(Context.NOTIFICATION_SERVICE);
            if (headline.isEmpty()) { manager.cancel("agents", 1); return true; }
            if (!manager.areNotificationsEnabled()) return false;
            NotificationChannel channel = new NotificationChannel("jcode-agents", "Active agents", NotificationManager.IMPORTANCE_LOW);
            channel.setShowBadge(false);
            manager.createNotificationChannel(channel);
            Intent open = new Intent(activity, activity.getClass()).setAction(Intent.ACTION_MAIN).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP);
            PendingIntent pending = PendingIntent.getActivity(activity, 0, open, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
            Notification notification = new Notification.Builder(activity, "jcode-agents").setSmallIcon(android.R.drawable.stat_notify_sync).setContentTitle("jcode agents").setContentText(headline).setStyle(new Notification.BigTextStyle().bigText(headline)).setOngoing(true).setOnlyAlertOnce(true).setContentIntent(pending).build();
            manager.notify("agents", 1, notification); return true;
        });
    }
    public boolean postNotification(String json) {
        if (foreground) return false;
        return ui(() -> {
            NotificationManager manager = (NotificationManager)activity.getSystemService(Context.NOTIFICATION_SERVICE);
            if (!manager.areNotificationsEnabled()) return false;
            JSONObject info = new JSONObject(json);
            String session = info.optString("session_id", "");
            Intent open = new Intent(activity, activity.getClass()).setAction(Intent.ACTION_VIEW).setData(Uri.parse("jcode://session/" + Uri.encode(session))).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP | Intent.FLAG_ACTIVITY_CLEAR_TOP);
            PendingIntent pending = PendingIntent.getActivity(activity, session.hashCode(), open, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
            manager.createNotificationChannel(new NotificationChannel("jcode-turns", "Session updates", NotificationManager.IMPORTANCE_DEFAULT));
            Intent reply = new Intent(open).setAction("sh.jcode.REPLY");
            int mutable = Build.VERSION.SDK_INT >= 31 ? PendingIntent.FLAG_MUTABLE : 0;
            PendingIntent replyPending = PendingIntent.getActivity(activity, session.hashCode(), reply, PendingIntent.FLAG_UPDATE_CURRENT | mutable);
            Notification.Action action = new Notification.Action.Builder(android.R.drawable.ic_menu_send, "Reply", replyPending).addRemoteInput(new RemoteInput.Builder("reply").setLabel("Message jcode").build()).build();
            Notification notification = new Notification.Builder(activity, "jcode-turns").setSmallIcon(android.R.drawable.stat_notify_chat).setContentTitle(info.optString("title", "jcode")).setContentText(info.optString("body")).setStyle(new Notification.BigTextStyle().bigText(info.optString("body"))).setContentIntent(pending).addAction(action).setAutoCancel(true).build();
            manager.notify("turns", session.hashCode(), notification); return true;
        });
    }
    public boolean indexSessions(String json) {
        return ui(() -> {
            ShortcutManager manager = activity.getSystemService(ShortcutManager.class);
            if (manager == null) return false;
            JSONArray rows = new JSONArray(json);
            // Sign-out must remove private session titles even when publishing
            // replacement shortcuts is temporarily rate-limited by Android.
            if (rows.length() == 0) { manager.removeAllDynamicShortcuts(); return true; }
            if (manager.isRateLimitingActive()) return false;
            ArrayList<ShortcutInfo> shortcuts = new ArrayList<>();
            // Static New/Ask entries share the per-activity quota with sessions.
            // Keep this count in sync with res/xml/shortcuts.xml.
            final int staticShortcutCount = 2;
            int capacity = Math.max(0, manager.getMaxShortcutCountPerActivity() - staticShortcutCount);
            int count = Math.min(rows.length(), capacity);
            for (int i = 0; i < count; i++) {
                JSONArray row = rows.getJSONArray(i);
                String id = row.getString(0), title = row.getString(1);
                if (id.isEmpty() || title.trim().isEmpty()) continue;
                Intent intent = new Intent(activity, activity.getClass()).setAction(Intent.ACTION_VIEW).setData(Uri.parse("jcode://session/" + Uri.encode(id)));
                shortcuts.add(new ShortcutInfo.Builder(activity, "session-" + id).setShortLabel(title).setIntent(intent).build());
            }
            return manager.setDynamicShortcuts(shortcuts);
        });
    }

    /** Only private cache camera files, shared by an explicit temporary URI grant. */
    public static final class AttachmentProvider extends ContentProvider {
        public boolean onCreate() { return true; }
        private File file(Uri uri) throws FileNotFoundException {
            String name = uri.getLastPathSegment();
            if (uri.getPathSegments().size() != 1 || name == null || !name.matches("camera-[0-9]+\\.(jpg|mp4)")) throw new FileNotFoundException("Invalid camera URI");
            File cache = getContext().getCacheDir();
            if (cache == null) throw new FileNotFoundException("Camera cache unavailable");
            File directory = new File(cache, "camera");
            File result = new File(directory, name);
            try {
                if (!result.getCanonicalFile().getParentFile().equals(directory.getCanonicalFile())) throw new FileNotFoundException("Invalid camera path");
            } catch (IOException e) { throw new FileNotFoundException(e.getMessage()); }
            return result;
        }
        public ParcelFileDescriptor openFile(Uri uri, String mode) throws FileNotFoundException {
            int flags = "r".equals(mode) ? ParcelFileDescriptor.MODE_READ_ONLY :
                ("w".equals(mode) || "wt".equals(mode)) ? ParcelFileDescriptor.MODE_WRITE_ONLY | ParcelFileDescriptor.MODE_TRUNCATE :
                "rw".equals(mode) ? ParcelFileDescriptor.MODE_READ_WRITE :
                "rwt".equals(mode) ? ParcelFileDescriptor.MODE_READ_WRITE | ParcelFileDescriptor.MODE_TRUNCATE : -1;
            if (flags == -1) throw new FileNotFoundException("Unsupported camera access mode");
            return ParcelFileDescriptor.open(file(uri), flags);
        }
        public String getType(Uri uri) {
            try { return file(uri).getName().endsWith(".mp4") ? "video/mp4" : "image/jpeg"; }
            catch (FileNotFoundException e) { return null; }
        }
        public Cursor query(Uri uri, String[] projection, String selection, String[] args, String sort) {
            try {
                File file = file(uri);
                String[] columns = projection == null ? new String[]{OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE} : projection;
                MatrixCursor cursor = new MatrixCursor(columns, 1);
                Object[] values = new Object[columns.length];
                for (int i = 0; i < columns.length; i++) values[i] = OpenableColumns.DISPLAY_NAME.equals(columns[i]) ? file.getName() : OpenableColumns.SIZE.equals(columns[i]) ? file.length() : null;
                cursor.addRow(values); return cursor;
            } catch (FileNotFoundException e) { return null; }
        }
        public Uri insert(Uri uri, ContentValues values) { throw new UnsupportedOperationException(); }
        public int update(Uri uri, ContentValues values, String selection, String[] args) { throw new UnsupportedOperationException(); }
        public int delete(Uri uri, String selection, String[] args) { throw new UnsupportedOperationException(); }
    }
}
