package org.jcode.mobile.nativeservicestests;

import android.app.Activity;
import android.app.Instrumentation;
import android.content.Context;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.net.Uri;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.ResultReceiver;
import android.provider.MediaStore;
import java.io.File;
import java.lang.reflect.Field;
import java.lang.reflect.Method;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.atomic.AtomicReference;
import java.util.function.Consumer;

/** One owner instrumentation session, with a real separately-UIDed Activity recipient. */
public final class CameraOwnerInstrumentation extends Instrumentation {
    private static final String TARGET = "org.jcode.mobile";
    private static final String TEST = "org.jcode.mobile.nativeservicestests";
    private static final int GRANTS = Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_GRANT_WRITE_URI_PERMISSION;
    @Override public void onCreate(Bundle args) { super.onCreate(args); start(); }
    private static void check(boolean value, String message) { StorageInstrumentation.check(value, message); }
    private static Field field(Class<?> type, String name) throws Exception {
        Field field = type.getDeclaredField(name); field.setAccessible(true); return field;
    }
    private static Method method(Class<?> type, String name, Class<?>... params) throws Exception {
        Method method = type.getDeclaredMethod(name, params); method.setAccessible(true); return method;
    }
    private static Intent prepare(Context context, Object services, boolean video) throws Exception {
        Class<?> type = services.getClass();
        Intent intent = (Intent)method(type, "prepareCameraOutput", boolean.class).invoke(services, video);
        Uri uri = (Uri)field(type, "cameraUri").get(services);
        File file = (File)field(type, "cameraFile").get(services);
        check(uri != null && file != null && file.isFile() && file.length() == 0, "Private production output missing");
        check((TARGET + ".attachments").equals(uri.getAuthority()), "Output not private provider");
        check(file.getCanonicalFile().getParentFile().equals(new File(context.getCacheDir(), "camera").getCanonicalFile()), "Output escaped cache");
        check((video ? MediaStore.ACTION_VIDEO_CAPTURE : MediaStore.ACTION_IMAGE_CAPTURE).equals(intent.getAction()), "Wrong capture action");
        check((video ? "video/mp4" : "image/jpeg").equals(context.getContentResolver().getType(uri)), "Wrong output type");
        check(intent.getFlags() == GRANTS && uri.equals(intent.getParcelableExtra(MediaStore.EXTRA_OUTPUT))
                && intent.getClipData().getItemCount() == 1 && uri.equals(intent.getClipData().getItemAt(0).getUri()), "Not an exact URI grant");
        return intent;
    }
    private static void video(Context context, Object services, boolean local, int bytes, int seconds) throws Exception {
        Class<?> type = services.getClass();
        field(type, "mediaLocal").setBoolean(services, local);
        field(type, "videoBytes").setInt(services, bytes);
        Intent capture = prepare(context, services, true);
        check(capture.getLongExtra(MediaStore.EXTRA_SIZE_LIMIT, 0) == (local ? 64 : 256) * 1024 * 1024,
                "Capture hint should bound raw storage, not the wire payload");
        check(capture.getIntExtra(MediaStore.EXTRA_DURATION_LIMIT, 0) == seconds, "Wrong capture duration");
        File clip = (File)field(type, "cameraFile").get(services);
        method(type, "cleanupCamera").invoke(services);
        check(!clip.exists() && field(type, "cameraUri").get(services) == null, "Video cleanup left output");
    }
    private static Bundle reply(Consumer<ResultReceiver> send) throws Exception {
        CountDownLatch ready = new CountDownLatch(1);
        AtomicReference<Bundle> result = new AtomicReference<>();
        AtomicInteger resultCode = new AtomicInteger(Activity.RESULT_CANCELED);
        ResultReceiver receiver = new ResultReceiver(new Handler(Looper.getMainLooper())) {
            @Override protected void onReceiveResult(int code, Bundle data) {
                resultCode.set(code); result.set(data); ready.countDown();
            }
        };
        send.accept(CameraResultReceiver.forIpc(receiver));
        check(ready.await(30, TimeUnit.SECONDS), "External camera recipient timed out");
        Bundle response = result.get();
        check(resultCode.get() == Activity.RESULT_OK && response != null && "PASS".equals(response.getString("result")),
                "External camera checks failed: " + (response == null ? "no reply" : response.getString("failure")));
        return response;
    }
    @Override public void onStart() {
        Bundle result = new Bundle();
        Throwable failure = null;
        Object services = null;
        Class<?> type = null;
        ResultReceiver control = null;
        try {
            Context context = getTargetContext();
            check(TARGET.equals(context.getPackageName()), "Owner runner must target production package");
            check(android.os.Process.myUid() == context.getApplicationInfo().uid, "Owner UID mismatch");
            check(context.getPackageManager().getApplicationInfo(TEST, 0).uid != android.os.Process.myUid(), "External UID must differ");
            type = context.getClassLoader().loadClass("org.jcode.mobile.AndroidServices");
            Class<?> unsafeClass = Class.forName("sun.misc.Unsafe");
            services = unsafeClass.getMethod("allocateInstance", Class.class).invoke(field(unsafeClass, "theUnsafe").get(null), type);
            final StorageInstrumentation.PrivateActivity[] activity = new StorageInstrumentation.PrivateActivity[1];
            runOnMainSync(() -> activity[0] = new StorageInstrumentation.PrivateActivity(context));
            field(type, "activity").set(services, activity[0]);
            // Preparing and cancelling a video must not leave output or grant
            // a second URI to the subsequent external photo recipient.
            video(context, services, true, 1024 * 1024, 20);
            video(context, services, true, 512 * 1024, 10);
            video(context, services, false, 16 * 1024 * 1024, 90);
            Intent capture = prepare(context, services, false);
            Uri uri = (Uri)field(type, "cameraUri").get(services);
            File file = (File)field(type, "cameraFile").get(services);
            Uri malformed = uri.buildUpon().appendPath("..").appendPath("camera-0.jpg").build();
            try (android.os.ParcelFileDescriptor descriptor = context.getContentResolver().openFileDescriptor(malformed, "r")) {
                throw new AssertionError("Production provider accepted malformed path: " + (descriptor != null));
            } catch (java.io.FileNotFoundException expected) { /* Exercise provider validation under owner UID. */ }
            Bundle checks = new Bundle(); checks.putString("uri", uri.toString()); checks.putString("phase", "granted");
            Bundle granted = reply(receiver -> {
                capture.setAction(null).setClassName(TEST, TEST + ".CameraGrantActivity")
                        .putExtra("checks", checks).putExtra("reply", receiver)
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
                context.startActivity(capture);
            });
            control = granted.getParcelable("control");
            check(control != null, "External recipient control missing");
            result.putString("external", granted.getString("camera"));
            // The external Activity is STILL ALIVE: its grant has not been
            // automatically revoked by Activity finish or instrumentation startup.
            byte[] jpeg = (byte[])method(type, "jpeg", Uri.class).invoke(services, uri);
            Bitmap decoded = BitmapFactory.decodeByteArray(jpeg, 0, jpeg.length);
            check(decoded != null && decoded.getWidth() == 8 && decoded.getHeight() == 6, "Production JPEG conversion lost external payload");
            decoded.recycle();
            method(type, "cleanupCamera").invoke(services);
            check(!file.exists() && field(type, "cameraUri").get(services) == null && field(type, "cameraFile").get(services) == null, "Production cleanup left output");
            final ResultReceiver external = control;
            Bundle revoked = reply(receiver -> { Bundle request = new Bundle(); request.putParcelable("reply", receiver); external.send(1, request); });
            control = null;
            result.putString("revoked", revoked.getString("camera"));
            result.putString("camera", "PASS: real distinct UID intent grant, JPEG write/read, sibling/traversal denial, production decode/cleanup, explicit revocation while recipient alive");
        } catch (Throwable error) { failure = error; }
        finally {
            if (services != null && type != null) try { method(type, "cleanupCamera").invoke(services); }
            catch (Throwable error) { if (failure == null) failure = error; else failure.addSuppressed(error); }
            if (control != null) control.send(2, new Bundle());
        }
        result.putString("result", failure == null ? "PASS" : "FAIL");
        if (failure != null) result.putString("failure", android.util.Log.getStackTraceString(failure));
        finish(failure == null ? Activity.RESULT_OK : Activity.RESULT_CANCELED, result);
    }
}
