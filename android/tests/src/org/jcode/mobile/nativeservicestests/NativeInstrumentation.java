package org.jcode.mobile.nativeservicestests;

import android.app.Activity;
import android.app.Dialog;
import android.app.Instrumentation;
import android.app.NativeActivity;
import android.app.UiAutomation;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.os.Bundle;
import android.os.SystemClock;
import android.text.Editable;
import android.text.InputType;
import android.text.Selection;
import android.text.SpannableStringBuilder;
import android.view.SurfaceView;
import android.view.View;
import android.widget.FrameLayout;
import android.widget.SeekBar;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityNodeProvider;
import android.view.accessibility.AccessibilityManager;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.InputConnection;
import java.lang.reflect.Field;
import java.util.concurrent.Callable;
import java.util.concurrent.FutureTask;
import java.util.concurrent.atomic.AtomicReference;

/** No Java app UI. Operates on the installed GPUI NativeActivity and native semantic tree. */
public final class NativeInstrumentation extends Instrumentation {
    private Activity activity;
    private AccessibilityNodeProvider provider;
    private int fieldId;
    private String original;
    private ClipData previousClip;
    private boolean clipboardSaved;
    private ClipboardManager clipboard;
    private Bundle arguments = new Bundle();
    @Override public void onCreate(Bundle args) {
        super.onCreate(args);
        if (args != null) arguments = new Bundle(args);
        start();
    }
    private static void check(boolean value, String message) { StorageInstrumentation.check(value, message); }
    private <T> T ui(Callable<T> action) throws Exception {
        FutureTask<T> task = new FutureTask<>(action); runOnMainSync(task); return task.get();
    }
    private static Object field(Object object, String name) throws Exception {
        Field field = object.getClass().getDeclaredField(name); field.setAccessible(true); return field.get(object);
    }
    private void checkAttachmentVideo() throws Exception {
        // Synthetic 3s silent VP8 WebM: ffmpeg color=c=blue:s=160x96:r=1, libvpx, bitexact.
        byte[] clip = android.util.Base64.decode(
                "GkXfo59ChoEBQveBAULygQRC84EIQoKEd2VibUKHgQJChYECGFOAZwEAAAAAAAJWEU2bdLpNu4tTq4QVSalmU6yBoU27i1OrhBZU"
                + "rmtTrIHGTbuMU6uEElTDZ1OsggEiTbuMU6uEHFO7a1OsggJA7AEAAAAAAABZAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"
                + "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAVSalmoCrXsYMPQkBNgIRM"
                + "YXZmV0GETGF2ZkSJiECncAAAAAAAFlSua9euAQAAAAAAAE7XgQFzxYgAAAAAAAAAAZyBACK1nIN1bmSIgQCGhVZfVlA4g4EBI+OD"
                + "hDuaygDgkLCBoLqBYJqBAlWwhFW5gQFV7oEA7AEAAAAAAAACAAASVMNn0HNzzWPAi2PFiAAAAAAAAAABZ8iYRaOHRU5DT0RFUkSH"
                + "i0xhdmMgbGlidnB4Z8ihRaOIRFVSQVRJT05Eh5MwMDowMDowMy4wMDAwMDAwMDAAH0O2dUDD54EAo8qBAACAcAUAnQEqoABgAAcH"
                + "CIWFiJmEiCWCAnTyQOiKyCGqpNdxDqqTXcQ6qk13EOqpNdxDqqTXbQD+7c7f/jeP8l39u+3kRhnWAKO3gQPoAHEDABwQpAAYABi3"
                + "9AwABBoACwAFgALAAWAAsABX+P7zaZf+wd//6Dv//Qd/qmcszhXnwKO5gQfQALEDABwQeAAYB2AQM/7mmYAINAAWAAsABYACwAFg"
                + "AK/w/vhBy/99AP+9AP+9AP8X/XeLSUgAHFO7a5G7j7OBALeK94EB8YIBd/CBAw==", android.util.Base64.DEFAULT);
        Object services = field(activity, "services");
        AtomicReference<?> active = (AtomicReference<?>)field(services, "video");
        java.lang.reflect.Method play = services.getClass().getMethod("playVideo", byte[].class);
        try {
            check(Boolean.FALSE.equals(play.invoke(services, new byte[0])), "Accepted empty video");
            check(Boolean.TRUE.equals(play.invoke(services, clip)), "WebM request rejected");
            Object video = active.get();
            play.invoke(services, clip);
            check(video != null && video == active.get(), "Duplicate tap replaced player");
            for (int i = 0; i < 200; i++) {
                if (ui(() -> ((SeekBar)field(video, "seek")).getProgress() > 0)) break;
                SystemClock.sleep(50);
            }
            ui(() -> {
                SeekBar seek = (SeekBar)field(video, "seek");
                check(seek.isEnabled() && seek.getProgress() > 0, "Decoder did not advance WebM playback");
                Dialog dialog = (Dialog)field(video, "dialog");
                dialog.onBackPressed();
                check(!dialog.isShowing() && active.get() == null && field(video, "player") == null
                        && ((android.media.MediaDataSource)field(video, "source")).getSize() == 0,
                        "Back retained attachment or decoder");
                return null;
            });
        } finally {
            ui(() -> services.getClass().getMethod("closeVideo").invoke(services));
        }
    }
    private View nativeHost(View content) throws Exception {
        Class<?> adapter = activity.getClassLoader().loadClass("org.jcode.mobile.GpuiAccessibility");
        java.lang.reflect.Method discover = adapter.getDeclaredMethod("findNativeHost", View.class);
        discover.setAccessible(true);
        return (View)discover.invoke(null, content);
    }
    private void checkHostDiscovery() throws Exception {
        ui(() -> {
            check(nativeHost(null) == null, "Null content selected as host");
            FrameLayout detached = new FrameLayout(activity);
            detached.addView(new View(activity));
            check(nativeHost(detached) == null, "Generic content/container selected as native host");
            check(nativeHost((View)field(activity, "input")) == null, "IME endpoint selected as native host");
            SurfaceView alternate = new SurfaceView(activity);
            detached.addView(alternate);
            check(nativeHost(detached) == alternate, "Alternate SurfaceView host not found");
            View host = nativeHost(activity.findViewById(android.R.id.content));
            check(host != null && "android.app.NativeActivity$NativeContentView".equals(host.getClass().getName()),
                    "Actual NativeActivity takeSurface owner not found");
            check(host != activity.getWindow().getDecorView() && host != field(activity, "input"), "Unsafe host selected");
            return null;
        });
    }
    private void checkKeyboardConfiguration() throws Exception {
        ui(() -> {
            View input = (View)field(activity, "input");
            java.lang.reflect.Method configure = activity.getClass().getMethod(
                    "gpuiTextInputConfiguration", int.class, int.class, String.class);
            EditorInfo originalInfo = new EditorInfo();
            BaseInputConnection connection = (BaseInputConnection)input.onCreateInputConnection(originalInfo);
            check(connection != null, "Missing production input connection for EditorInfo checks");
            Editable editable = connection.getEditable();
            SpannableStringBuilder saved = new SpannableStringBuilder(editable);
            String[] hints = input.getAutofillHints();
            String originalHint = hints == null || hints.length == 0 ? "" : hints[0];
            int flags = EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_FLAG_NO_FULLSCREEN;
            try {
                int email = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_EMAIL_ADDRESS
                        | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;
                check(Boolean.TRUE.equals(configure.invoke(activity, email, flags | EditorInfo.IME_ACTION_NEXT,
                        "emailAddress")), "Email configuration rejected");
                EditorInfo info = new EditorInfo();
                input.onCreateInputConnection(info);
                check(info.inputType == email && (info.imeOptions & EditorInfo.IME_MASK_ACTION) == EditorInfo.IME_ACTION_NEXT,
                        "Production EditorInfo discarded email/Next configuration");
                check((info.inputType & (InputType.TYPE_TEXT_FLAG_MULTI_LINE | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES)) == 0,
                        "Email inherited sentence capitalization or multiline flags");
                check(input.getAutofillHints() != null && "emailAddress".equals(input.getAutofillHints()[0]),
                        "Email autofill hint not forwarded");
                check(Boolean.FALSE.equals(field(input, "configurationDirty")), "Fresh EditorInfo left dirty hints");
                configure.invoke(activity, email, flags | EditorInfo.IME_ACTION_NEXT, "emailAddress");
                check(Boolean.FALSE.equals(field(input, "configurationDirty")), "Unchanged hints scheduled an input restart");

                // Mutate only the InputConnection's Android bookkeeping, not GPUI
                // or nativeEdit. Restore all text/spans before returning to the app.
                editable.replace(0, editable.length(), "draft-é");
                Selection.setSelection(editable, editable.length());
                BaseInputConnection.setComposingSpans(editable);
                int composingStart = BaseInputConnection.getComposingSpanStart(editable);
                int composingEnd = BaseInputConnection.getComposingSpanEnd(editable);
                int otpOptions = flags | EditorInfo.IME_ACTION_GO | EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING;
                configure.invoke(activity, InputType.TYPE_CLASS_NUMBER, otpOptions, "smsOTPCode");
                check(Boolean.TRUE.equals(field(input, "configurationDirty")), "Changed attributes were not queued");
                check("draft-é".contentEquals(editable), "Configuration replaced the composing shadow draft");
                check(BaseInputConnection.getComposingSpanStart(editable) == composingStart
                        && BaseInputConnection.getComposingSpanEnd(editable) == composingEnd,
                        "Configuration removed composing spans");
                info = new EditorInfo();
                BaseInputConnection recreated = (BaseInputConnection)input.onCreateInputConnection(info);
                check(recreated.getEditable() == editable, "Connection recreation lost shared composing bookkeeping");
                check(info.inputType == InputType.TYPE_CLASS_NUMBER && info.imeOptions == otpOptions,
                        "OTP numeric/Go/private-learning hints not applied");
                check(info.initialSelStart == editable.length() && info.initialSelEnd == editable.length(),
                        "Connection recreation reset shadow selection");
                check(input.getAutofillHints() != null && "smsOTPCode".equals(input.getAutofillHints()[0]),
                        "OTP autofill hint not forwarded");
                BaseInputConnection.removeComposingSpans(editable);
                int composer = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_MULTI_LINE
                        | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES | InputType.TYPE_TEXT_FLAG_AUTO_CORRECT;
                configure.invoke(activity, composer, flags | EditorInfo.IME_ACTION_SEND, "");
                info = new EditorInfo(); input.onCreateInputConnection(info);
                check(info.inputType == composer && (info.imeOptions & EditorInfo.IME_MASK_ACTION) == EditorInfo.IME_ACTION_SEND,
                        "Composer assistance/Send configuration not applied");
                check(input.getAutofillHints() == null || input.getAutofillHints().length == 0,
                        "Content-specific autofill hint leaked into composer");
            } finally {
                editable.clear(); editable.clearSpans(); editable.append(saved);
                configure.invoke(activity, originalInfo.inputType, originalInfo.imeOptions, originalHint);
                input.onCreateInputConnection(new EditorInfo());
            }
            return null;
        });
    }
    private void awaitText(String expected) throws Exception {
        for (int attempt = 0; attempt < 100; attempt++) {
            String value = ui(() -> {
                AccessibilityNodeInfo node = provider.createAccessibilityNodeInfo(fieldId);
                return node == null || node.getText() == null ? "" : node.getText().toString();
            });
            if (expected.equals(value)) return;
            SystemClock.sleep(50);
        }
        throw new AssertionError("Native GPUI field did not expose expected text after InputConnection edit (values redacted)");
    }
    private void awaitAccessibility(AccessibilityManager manager, boolean expected) throws Exception {
        for (int attempt = 0; attempt < 100; attempt++) {
            if (ui(() -> manager.isEnabled()) == expected) return;
            SystemClock.sleep(50);
        }
        throw new AssertionError("Temporary accessibility connection did not reach/restore expected enabled state");
    }
    private int awaitEmptyNativeField() throws Exception {
        for (int attempt = 0; attempt < 200; attempt++) {
            int candidate = ui(() -> {
                // These are production snapshot IDs, not injected/synthetic nodes.
                Field itemsField = provider.getClass().getDeclaredField("items"); itemsField.setAccessible(true);
                java.util.Map<?, ?> items = (java.util.Map<?, ?>)itemsField.get(provider);
                for (Object key : items.keySet()) {
                    int id = ((Integer)key).intValue(); AccessibilityNodeInfo node = provider.createAccessibilityNodeInfo(id);
                    if (node != null && node.isEditable() && !node.isPassword() && (node.getText() == null || node.getText().length() == 0)) {
                        check(provider.performAction(id, AccessibilityNodeInfo.ACTION_FOCUS, null), "Native field focus rejected");
                        original = "";
                        return id;
                    }
                }
                return 0;
            });
            if (candidate != 0) return candidate;
            SystemClock.sleep(50);
        }
        throw new AssertionError("UNTESTABLE: no empty native editable demo field observable within 10 seconds with real accessibility enabled. No IME success claimed.");
    }
    private static String accessibilityPreferences(Context context) throws Exception {
        // Compare existing user preferences without logging service identities or
        // ever writing settings. UiAutomation registration is separate from them.
        android.content.ContentResolver resolver = context.getContentResolver();
        String state = android.provider.Settings.Secure.getString(resolver,
                android.provider.Settings.Secure.ACCESSIBILITY_ENABLED);
        String services = android.provider.Settings.Secure.getString(resolver,
                android.provider.Settings.Secure.ENABLED_ACCESSIBILITY_SERVICES);
        byte[] digest = java.security.MessageDigest.getInstance("SHA-256").digest(
                ("state=" + state + "\nservices=" + services).getBytes(java.nio.charset.StandardCharsets.UTF_8));
        StringBuilder hex = new StringBuilder();
        for (byte value : digest) hex.append(String.format(java.util.Locale.ROOT, "%02x", value & 255));
        return hex.toString();
    }
    private void verifyPostFinishCleanup() {
        Bundle result = new Bundle();
        try {
            check("org.jcode.mobile".equals(getTargetContext().getPackageName()), "Wrong cleanup-probe target");
            String expected = arguments.getString("expected_accessibility");
            String preferences = arguments.getString("expected_preferences");
            check("true".equals(expected) || "false".equals(expected), "Cleanup probe requires expected enabled state");
            check(preferences != null && preferences.matches("[0-9a-f]{64}"), "Cleanup probe requires original preferences fingerprint");
            AccessibilityManager manager = (AccessibilityManager)getTargetContext().getSystemService(Context.ACCESSIBILITY_SERVICE);
            // A fresh instrumentation invocation intentionally never calls
            // getUiAutomation(), launches an Activity, or changes user settings.
            awaitAccessibility(manager, Boolean.parseBoolean(expected));
            check(preferences.equals(accessibilityPreferences(getTargetContext())), "Accessibility user preferences changed during instrumentation");
            result.putString("accessibility_connection", "PASS: after framework finish, real enabled state and original user preferences restored");
            result.putString("result", "PASS");
            finish(Activity.RESULT_OK, result);
        } catch (Throwable error) {
            result.putString("result", "FAIL");
            result.putString("failure", android.util.Log.getStackTraceString(error));
            finish(Activity.RESULT_CANCELED, result);
        }
    }
    @Override public void onStart() {
        if ("true".equals(arguments.getString("cleanup_probe"))) {
            verifyPostFinishCleanup();
            return;
        }
        Bundle result = new Bundle();
        Throwable failure = null;
        AccessibilityManager accessibility = (AccessibilityManager)getTargetContext().getSystemService(Context.ACCESSIBILITY_SERVICE);
        boolean originalAccessibility = false;
        String originalPreferences = null;
        boolean automationRequested = false;
        boolean cleanupProbeRequired = false;
        try {
            check("org.jcode.mobile".equals(getTargetContext().getPackageName()), "Wrong instrumentation target");
            check((getTargetContext().getApplicationInfo().flags & android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE) != 0, "Debug APK required");
            // A real, temporary framework accessibility connection drives nativeStatus.
            // Preserve existing accessibility services, and never force production state.
            originalAccessibility = ui(() -> accessibility.isEnabled());
            originalPreferences = accessibilityPreferences(getTargetContext());
            automationRequested = true;
            UiAutomation automation = getUiAutomation(UiAutomation.FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES);
            check(automation != null, "Cannot establish real instrumentation accessibility connection");
            awaitAccessibility(accessibility, true);
            Intent launch = new Intent(Intent.ACTION_MAIN).setClassName("org.jcode.mobile", "org.jcode.mobile.JcodeActivity")
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TASK).putExtra("gpui_demo", "todos");
            activity = startActivitySync(launch);
            check(activity instanceof NativeActivity, "Not the real NativeActivity");
            checkHostDiscovery();
            result.putString("host", "PASS: production discovery finds NativeContentView, rejects IME/generic containers, supports alternate SurfaceView");
            checkKeyboardConfiguration();
            result.putString("keyboard_configuration", "PASS: production EditorInfo email/OTP/composer hints, unchanged-hint suppression, composing shadow preservation across connection recreation (not IME restart timing parity)");
            for (int n = 0; n < 100 && provider == null; n++) {
                provider = ui(() -> { View host = nativeHost(activity.findViewById(android.R.id.content)); return host == null ? null : host.getAccessibilityNodeProvider(); });
                if (provider == null) SystemClock.sleep(50);
            }
            clipboard = (ClipboardManager)activity.getSystemService(Context.CLIPBOARD_SERVICE);
            ui(() -> {
                previousClip = clipboard.getPrimaryClip(); clipboardSaved = true;
                String marker = "jcode-native-clipboard-" + java.util.UUID.randomUUID();
                check(Boolean.TRUE.equals(activity.getClass().getMethod("gpuiWriteClipboard", String.class).invoke(activity, marker)), "Native host clipboard write rejected");
                check(marker.equals(activity.getClass().getMethod("gpuiReadClipboard").invoke(activity)), "Native host clipboard roundtrip mismatch");
                return null;
            });
            result.putString("clipboard", "PASS: real host copy/read marker roundtrip, restored in cleanup");
            checkAttachmentVideo();
            result.putString("video", "PASS: local WebM progress, single player, Back releases decoder and bytes");
            // Exercise adapter lifecycle callbacks on the real host, without sending an Intent/deep link.
            ui(() -> {
                Object services = field(activity, "services");
                check(Boolean.TRUE.equals(field(services, "foreground")), "Services did not resume");
                java.lang.reflect.Method play = services.getClass().getMethod("playVideo", byte[].class);
                byte[] pending = {0, 0, 0, 8, 'f', 't', 'y', 'p'};
                check(Boolean.TRUE.equals(play.invoke(services, pending)), "Could not open pending video");
                callActivityOnPause(activity);
                check(Boolean.FALSE.equals(field(services, "foreground")), "Services did not pause");
                check(field(services, "recorder") == null, "Pause retained audio recorder");
                check(((AtomicReference<?>)field(services, "video")).get() == null
                        && Boolean.FALSE.equals(play.invoke(services, pending)), "Video survived or opened during pause");
                callActivityOnResume(activity);
                check(Boolean.TRUE.equals(field(services, "foreground")), "Services did not resume again");
                return null;
            });
            result.putString("lifecycle", "PASS: real Activity pause/resume callbacks and service foreground/recorder state (not OS process recreation)");
            check(provider != null, "UNTESTABLE: native accessibility provider unavailable. No native-field IME success claimed.");
            fieldId = awaitEmptyNativeField();
            SystemClock.sleep(200);
            InputConnection connection = ui(() -> {
                View input = (View)field(activity, "input");
                check(input.getClass().getName().equals("org.jcode.mobile.GpuiInput"), "Not production GPUI input endpoint");
                return input.onCreateInputConnection(new EditorInfo());
            });
            check(connection != null, "No production InputConnection");
            ui(() -> { check(connection.setComposingText("draft", 1), "Compose rejected"); return null; });
            awaitText("draft");
            ui(() -> { check(connection.setComposingText("draftZ", 1), "Composition replacement rejected"); return null; });
            awaitText("draftZ");
            ui(() -> { check(connection.commitText("native", 1), "Commit rejected"); return null; });
            awaitText("native");
            ui(() -> { check(connection.deleteSurroundingText(1, 0), "Delete rejected"); return null; });
            awaitText("nativ");
            ui(() -> { check(connection.finishComposingText(), "Finish composition rejected"); connection.closeConnection(); return null; });
            result.putString("ime", "PASS: actual GPUI field observed after compose/replace/commit/delete through production InputConnection");
        } catch (Throwable error) { failure = error; }
        finally {
            try {
                if (activity != null && provider != null && original != null) {
                    ui(() -> {
                        Bundle args = new Bundle(); args.putCharSequence(AccessibilityNodeInfo.ACTION_ARGUMENT_SET_TEXT_CHARSEQUENCE, original);
                        check(provider.performAction(fieldId, AccessibilityNodeInfo.ACTION_SET_TEXT, args), "Cannot restore test field");
                        return null;
                    });
                    awaitText(original);
                }
            } catch (Throwable cleanup) { if (failure == null) failure = cleanup; else failure.addSuppressed(cleanup); }
            try {
                if (activity != null && clipboardSaved) ui(() -> {
                    if (previousClip != null) clipboard.setPrimaryClip(previousClip);
                    else if (android.os.Build.VERSION.SDK_INT >= 28) clipboard.clearPrimaryClip();
                    else throw new AssertionError("Cannot restore empty clipboard before API 28");
                    return null;
                });
            } catch (Throwable cleanup) { if (failure == null) failure = cleanup; else failure.addSuppressed(cleanup); }
            try {
                if (automationRequested) {
                    if (android.os.Build.VERSION.SDK_INT >= 31) {
                        // The no-accessibility flag was introduced in Android 12.
                        // Use only supported public API, then framework finish
                        // below performs final connection destruction.
                        check(getUiAutomation(UiAutomation.FLAG_DONT_USE_ACCESSIBILITY
                                | UiAutomation.FLAG_DONT_SUPPRESS_ACCESSIBILITY_SERVICES) != null,
                                "Cannot release temporary accessibility connection");
                        awaitAccessibility(accessibility, originalAccessibility);
                        check(originalPreferences.equals(accessibilityPreferences(getTargetContext())),
                                "Accessibility user preferences changed during instrumentation");
                        result.putString("accessibility_connection", "PASS: temporary accessibility released, original enabled state and user preferences restored");
                    } else {
                        // Android 11 and earlier ignore DONT_USE_ACCESSIBILITY,
                        // so reconnecting with it would keep accessibility ON.
                        // Public finish() disconnects the framework-owned client
                        // but also terminates this process. A NEW invocation must
                        // verify restoration after finish, never assume success.
                        cleanupProbeRequired = true;
                        result.putString("accessibility_connection", "PENDING: framework finish must disconnect accessibility, separate cleanup probe required");
                        result.putString("cleanup_expected_state", Boolean.toString(originalAccessibility));
                        result.putString("cleanup_expected_preferences", originalPreferences);
                    }
                }
            } catch (Throwable cleanup) { if (failure == null) failure = cleanup; else failure.addSuppressed(cleanup); }
        }
        result.putString("result", failure != null ? "FAIL" : cleanupProbeRequired ? "NEEDS_CLEANUP_PROBE" : "PASS");
        if (failure != null) result.putString("failure", android.util.Log.getStackTraceString(failure));
        finish(failure == null ? Activity.RESULT_OK : Activity.RESULT_CANCELED, result);
    }
}
