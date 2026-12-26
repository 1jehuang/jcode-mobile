package org.jcode.mobile;

import android.accessibilityservice.AccessibilityService;
import android.accessibilityservice.AccessibilityServiceInfo;
import android.app.Activity;
import android.app.Instrumentation;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.ContentResolver;
import android.content.ContentValues;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Color;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.SystemClock;
import android.provider.MediaStore;
import android.provider.Settings;
import android.util.Log;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.SurfaceControl;
import android.view.View;
import android.view.WindowInsets;
import android.view.WindowManager;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityWindowInfo;
import android.view.inspector.WindowInspector;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.BooleanSupplier;
import org.json.JSONArray;
import org.json.JSONObject;

/** Real WebView, WebChromeClient, WindowManager and injected touchscreen on a clean test UID. */
public final class InlineHtmlInstrumentation extends Instrumentation {
    private InlineHtmlTestActivity host;
    private InlineHtmlSurfaces surfaces;
    private InlineHtml legacy;
    private String port;
    private float density;
    private volatile int width, height, errors;
    private volatile float drag;
    private volatile boolean snapshot, rejectedSnapshot, isolatedSnapshot, moveWithDrag, badSize;

    private static void check(boolean condition, String message) {
        if (!condition) throw new AssertionError(message);
    }
    private void await(BooleanSupplier condition, String message) {
        await(condition, message, 9000);
    }
    private void await(BooleanSupplier condition, String message, long timeout) {
        long deadline = SystemClock.uptimeMillis() + timeout;
        while (!condition.getAsBoolean()) {
            if (SystemClock.uptimeMillis() > deadline) {
                throw new AssertionError(message + " width=" + width + " height=" + height
                        + " drag=" + drag + " errors=" + errors);
            }
            SystemClock.sleep(40);
        }
    }
    private boolean hostFocused() {
        AtomicBoolean focused = new AtomicBoolean();
        runOnMainSync(() -> focused.set(host.hasWindowFocus()));
        return focused.get();
    }
    private boolean imeVisible() {
        AtomicBoolean visible = new AtomicBoolean();
        runOnMainSync(() -> visible.set(host.getWindow().getDecorView().getRootWindowInsets()
                .isVisible(WindowInsets.Type.ime())));
        return visible.get();
    }
    private boolean green(int x, int y) {
        Bitmap screen = getUiAutomation().takeScreenshot();
        int pixel = screen.getPixel(Math.round(x * density), Math.round(y * density));
        screen.recycle();
        return Color.green(pixel) > 140 && Color.red(pixel) < 40;
    }
    private void pointer(long down, int action, float x, float y) {
        MotionEvent event = MotionEvent.obtain(down, SystemClock.uptimeMillis(), action, x * density, y * density, 0);
        event.setSource(InputDevice.SOURCE_TOUCHSCREEN);
        sendPointerSync(event);
        event.recycle();
        SystemClock.sleep(20);
    }
    private void gesture(int x, int y, int toX, int toY) {
        long down = SystemClock.uptimeMillis();
        pointer(down, MotionEvent.ACTION_DOWN, x, y);
        if (x != toX || y != toY) {
            for (int step = 1; step <= 10; step++) {
                pointer(down, MotionEvent.ACTION_MOVE, x + (toX - x) * step / 10f, y + (toY - y) * step / 10f);
            }
        }
        pointer(down, MotionEvent.ACTION_UP, toX, toY);
    }
    private void tap(int x, int y) { gesture(x, y, x, y); }

    // The fixture's opaque iframe can only signal the wrapper. Its title encodes
    // observable state so tests never need a JS bridge or script evaluation.
    private static JSONObject source() throws Exception {
        String inner = "<!doctype html><style>body{margin:0;background:#00bb77}button,input{position:absolute;"
                + "margin:0;left:0;width:200px;height:40px;box-sizing:border-box}button{width:100px}</style>"
                + "<div style='position:absolute;right:0;top:80px;width:40px;height:6px;background:red'></div>"
                + "<button onclick='send(++n)'>Tap</button><button style='left:110px' onclick='send(1000)'>Grow</button>"
                + "<input type=range min=0 max=100 value=0 style='top:50px' oninput='send(300+Number(this.value))'>"
                + "<input autofocus style='top:100px' oninput='send(400+this.value.length)'>"
                + "<script>let n=200;function send(h){parent.postMessage(h,'*')}send(n)</script>";
        String document = "<!doctype html><meta name=viewport content='width=device-width,initial-scale=1'>"
                + "<meta http-equiv=Content-Security-Policy content=\"default-src 'none'; script-src 'unsafe-inline'; "
                + "style-src 'unsafe-inline'; frame-src 'none'; connect-src 'none'\">"
                + "<style>body{margin:0}iframe{display:block;border:0;width:100%;height:200px}</style>"
                + "<script>let h=0;function size(){if(h)document.title='jc-size:'+innerWidth+':'+h}"
                + "onmessage=e=>{if(e.source!==document.querySelector('iframe').contentWindow||e.origin!=='null')return;"
                + "h=e.data;if(h===1000)document.querySelector('iframe').style.height='1000px';size()};"
                + "onresize=()=>{if(h===201)h=999;size()};onscroll=()=>{if(h>=1000){h=1000+Math.round(scrollY);size()}}</script>"
                + "<iframe sandbox=allow-scripts srcdoc=\"" + inner.replace("<", "&lt;").replace(">", "&gt;") + "\"></iframe>";
        return new JSONObject().put("title", "Test").put("document", document);
    }
    private String item(long id, int top, int width, int hidden, boolean insert) throws Exception {
        JSONObject item = new JSONObject().put("id", id)
                .put("frame", new JSONArray().put(20).put(top).put(width).put(200))
                .put("clip", new JSONArray().put(20).put(top + hidden).put(width).put(200 - hidden));
        if (insert) item.put("source", source());
        return new JSONArray().put(item).toString();
    }

    private JSONObject fixture(String name, boolean web) throws Exception {
        try (InputStream input = host.getAssets().open(name + ".html")) {
            ByteArrayOutputStream bytes = new ByteArrayOutputStream();
            byte[] buffer = new byte[8192];
            for (int n; (n = input.read(buffer)) != -1;) bytes.write(buffer, 0, n);
            return new JSONObject().put("title", "Preview").put("web", web)
                    .put("document", bytes.toString("UTF-8").replace("__PORT__", port).replace("__CASE__", name));
        }
    }
    private void mount(long id, JSONObject source) throws Exception {
        JSONArray batch = new JSONArray(item(id, 100, 300, 0, false));
        batch.getJSONObject(0).put("source", source);
        height = 0;
        check(surfaces.update(batch.toString()), "Could not mount fixture");
    }
    private String clipboard() {
        ClipData clip = host.getSystemService(ClipboardManager.class).getPrimaryClip();
        return clip == null ? "" : clip.getItemAt(0).getText().toString();
    }
    private void expectBrowser(String url) {
        await(() -> !host.external.isEmpty(), "Browser did not open");
        Intent intent = host.external.remove();
        check(Intent.ACTION_VIEW.equals(intent.getAction()) && intent.hasCategory(Intent.CATEGORY_BROWSABLE)
                && url.equals(intent.getDataString()) && intent.getComponent() == null, "Wrong browser intent");
    }
    private int readerTop() {
        Bitmap screen = getUiAutomation().takeScreenshot();
        try {
            for (int y = 1; y < screen.getHeight() / 2; y++) {
                int pixel = screen.getPixel(Math.round(290 * density), y);
                if (Color.green(pixel) > 140 && Color.red(pixel) < 40) return Math.round(y / density);
            }
            return -1;
        } finally { screen.recycle(); }
    }
    private AccessibilityNodeInfo shareNode(AccessibilityNodeInfo node) {
        if (node == null) return null;
        if (node.isVisibleToUser() && node.isEnabled() && node.isClickable()
                && ("Share".equals(String.valueOf(node.getText()))
                    || "Share".equals(String.valueOf(node.getContentDescription())))) return node;
        for (int i = 0; i < node.getChildCount(); i++) {
            AccessibilityNodeInfo match = shareNode(node.getChild(i));
            if (match != null) return match;
        }
        return null;
    }
    private AccessibilityNodeInfo shareNode() {
        for (AccessibilityWindowInfo window : getUiAutomation().getWindows()) {
            AccessibilityNodeInfo root = window.getRoot();
            if (root == null || !host.getPackageName().equals(String.valueOf(root.getPackageName()))) continue;
            AccessibilityNodeInfo match = shareNode(root);
            if (match != null) return match;
        }
        return null;
    }
    private void accessibleShare(boolean guard) throws Exception {
        // The passive card lives in a separate window. Use Chromium's real
        // virtual button before any touch, not a synthetic DOM click.
        AccessibilityServiceInfo info = getUiAutomation().getServiceInfo();
        int previous = info.flags;
        info.flags |= AccessibilityServiceInfo.FLAG_RETRIEVE_INTERACTIVE_WINDOWS;
        getUiAutomation().setServiceInfo(info);
        try {
            // Chromium can replace its initial virtual tree after first paint.
            // Refresh the target while waiting, but click exactly once.
            await(() -> {
                AccessibilityNodeInfo node = shareNode();
                if (node == null || !node.refresh()) return false;
                if (node.isAccessibilityFocused()) return true;
                node.performAction(AccessibilityNodeInfo.ACTION_ACCESSIBILITY_FOCUS);
                return false;
            }, "No focused accessible WebView share control");
            AccessibilityNodeInfo share = shareNode();
            check(share != null && share.refresh() && share.isAccessibilityFocused(), "Virtual focus not established");
            if (guard) {
                // Probe the native gate without guest JS. DOM focus and a stale
                // accessible node outside the panel must not enable actions.
                check(share.performAction(AccessibilityNodeInfo.ACTION_FOCUS), "Virtual input focus refused");
                await(() -> height == 113 && green(30, 110), "Focus armed a native action");
                surfaces.update(item(14, 100, 300, 50, false));
                await(() -> !green(30, 110), "Button not clipped");
                check(share.performAction(AccessibilityNodeInfo.ACTION_CLICK), "Clipped node disappeared");
                await(() -> height == 114 && host.external.isEmpty(), "Clipped click enabled a native action");
                return;
            }
            check(host.external.isEmpty() && height == 180, "Focus alone invoked an action");
            check(share.performAction(AccessibilityNodeInfo.ACTION_CLICK), "Virtual ACTION_CLICK refused");
            await(() -> height == 182 && !host.external.isEmpty(), "Accessible activation did not share");
            check(Intent.ACTION_CHOOSER.equals(host.external.remove().getAction()) && host.external.isEmpty(),
                    "Virtual activation did not launch exactly one sheet");
        } finally {
            info.flags = previous;
            getUiAutomation().setServiceInfo(info);
        }
    }
    private void keyboardReader(int top) {
        // The link has a blue focus marker. Traverse the actual dialog without
        // touching the WebView first. Tab alone must never activate a link.
        for (int i = 0; i < 5 && green(290, top + 50); i++) {
            sendKeyDownUpSync(KeyEvent.KEYCODE_TAB);
            SystemClock.sleep(150);
        }
        check(!green(290, top + 50) && host.external.isEmpty(), "Keyboard-only link focus");
        sendKeyDownUpSync(KeyEvent.KEYCODE_ENTER);
        expectBrowser("https://example.test/a?q=user@example.test#two");
    }
    private boolean documentVisible(String name) {
        AccessibilityNodeInfo root = getUiAutomation().getRootInActiveWindow();
        if (root == null || !String.valueOf(root.getPackageName()).endsWith("documentsui")) return false;
        if (name == null) return true;
        for (AccessibilityNodeInfo item : root.findAccessibilityNodeInfosByText(name)) {
            if (!name.equals(String.valueOf(item.getText()))) continue;
            while (item != null && !item.isClickable()) item = item.getParent();
            if (item != null && item.performAction(AccessibilityNodeInfo.ACTION_CLICK)) return true;
        }
        return false;
    }
    private void picker() throws Exception {
        if (Build.VERSION.SDK_INT < 29) return; // Creating an owned download needs no permissions on Q+.
        String name = "jcode-" + SystemClock.uptimeMillis() + ".txt";
        ContentValues meta = new ContentValues();
        meta.put(MediaStore.MediaColumns.DISPLAY_NAME, name);
        meta.put(MediaStore.MediaColumns.MIME_TYPE, "text/plain");
        meta.put(MediaStore.MediaColumns.IS_PENDING, 1);
        ContentResolver resolver = host.getContentResolver();
        Uri uri = resolver.insert(MediaStore.Downloads.EXTERNAL_CONTENT_URI, meta);
        check(uri != null, "No fixture download");
        try {
            try (OutputStream out = resolver.openOutputStream(uri)) {
                out.write("picked by user".getBytes(StandardCharsets.UTF_8));
            }
            meta.clear();
            meta.put(MediaStore.MediaColumns.IS_PENDING, 0);
            resolver.update(uri, meta, null, null);
            tap(245, 160);
            await(() -> host.picking != null && documentVisible(null), "File chooser did not open");
            check("text/plain".equals(host.picking.getType()) && host.picking.hasCategory(Intent.CATEGORY_OPENABLE)
                    && !host.picking.getBooleanExtra(Intent.EXTRA_ALLOW_MULTIPLE, false), "Single file picker MIME");
            int first = host.pickerCode;
            await(() -> documentVisible(name), "Could not select synthetic download");
            await(() -> host.picking == null && height == 190, "Chosen file did not reach the HTML File API");
            tap(245, 240);
            await(() -> host.picking != null && documentVisible(null), "Multiple picker did not open");
            String[] types = host.picking.getStringArrayExtra(Intent.EXTRA_MIME_TYPES);
            check(host.picking.getBooleanExtra(Intent.EXTRA_ALLOW_MULTIPLE, false)
                    && types != null && types.length == 2 && host.pickerCode != first, "Picker MIME, mode or request reuse");
            runOnMainSync(() -> check(!host.picker.result(first, Activity.RESULT_OK, new Intent().setData(uri)),
                    "Stale selection hijacked a second input"));
            getUiAutomation().performGlobalAction(AccessibilityService.GLOBAL_ACTION_BACK);
            await(() -> host.picking == null && hostFocused(), "Picker cancel stuck");
        } finally { resolver.delete(uri, null, null); }
    }
    @SuppressWarnings("deprecation")
    private void actions() throws Exception {
        mount(10, fixture("actions", true));
        await(() -> height == 180 && green(305, 240), "Inline fetch before first interaction");
        check(host.external.isEmpty() && host.picking == null && InlineHtmlTestActivity.draft == null,
                "Synthetic click or onload obtained native activation");
        sendKeyDownUpSync(KeyEvent.KEYCODE_TAB);
        check(hostFocused() && host.external.isEmpty(), "Passive panel intercepted host Tab");
        accessibleShare(false);
        tap(65, 120);
        await(() -> height == 181 && "Copy ✓".equals(clipboard()), "Clipboard and one action per gesture");
        sendKeyDownUpSync(KeyEvent.KEYCODE_ENTER);
        await(() -> height == 189, "Keyboard activation");
        check(host.external.isEmpty(), "Duplicate action was dispatched");
        tap(155, 120);
        expectBrowser("https://example.test/a?q=user@example.test#two");
        tap(245, 120);
        expectBrowser("http://example.test/open");
        tap(65, 160);
        await(() -> height == 182 && !host.external.isEmpty(), "Share response");
        Intent chooser = host.external.remove();
        Intent share = chooser.getParcelableExtra(Intent.EXTRA_INTENT);
        check(Intent.ACTION_CHOOSER.equals(chooser.getAction()) && Intent.ACTION_SEND.equals(share.getAction())
                && "text/plain".equals(share.getType()) && "Share ✓".equals(share.getStringExtra(Intent.EXTRA_TEXT)),
                "Expected a text-only share sheet");
        tap(155, 160);
        await(() -> "Draft ✓".equals(InlineHtmlTestActivity.draft) && hostFocused() && height == 183,
                "Draft JNI or focus handoff");
        tap(65, 200);
        await(() -> height == 184, "Credential-bearing URL accepted");
        tap(155, 200);
        await(() -> height == 185 && "Copy ✓".equals(clipboard()), "UTF-8 byte limit");
        tap(245, 200);
        await(() -> height == 186, "Delayed action accepted");
        tap(65, 240);
        await(() -> height == 187, "Non-HTTP link accepted");
        check(host.external.isEmpty(), "Rejected actions escaped the WebView");
        tap(155, 240);
        await(() -> height == 188 && clipboard().length() == 2048, "4096 UTF-8 bytes should fit");
        picker();
        surfaces.update("[]");
        await(() -> hostFocused() && !green(305, 240), "Actions panel retained");

        InlineHtmlTestActivity.draft = null;
        InlineHtmlTestActivity.acceptDraft = false;
        check(legacy.open("0\n" + fixture("reader", true)), "Connected reader not queued");
        await(() -> !hostFocused() && readerTop() > 0, "Connected reader not drawn");
        int top = readerTop();
        keyboardReader(top);
        tap(135, top + 20);
        expectBrowser("https://example.test/a?q=user@example.test#two");
        tap(135, top + 60);
        await(() -> "Draft ✓".equals(InlineHtmlTestActivity.draft), "Reader draft did not reach JNI");
        check(!hostFocused() && readerTop() > 0, "Rejected draft dismissed reader");
        InlineHtmlTestActivity.draft = null;
        InlineHtmlTestActivity.acceptDraft = true;
        tap(135, top + 60);
        await(() -> "Draft ✓".equals(InlineHtmlTestActivity.draft) && hostFocused(), "Draft did not dismiss reader");
        check(errors == 1, "Action caused fallback");
    }

    private void nativeGuard() throws Exception {
        JSONObject probe = fixture("native-guard", false);
        probe.remove("web");
        check(legacy.open("25\n" + probe), "Guard snapshot not queued");
        await(() -> isolatedSnapshot, "Snapshot received a port or failed to render");
        mount(14, probe);
        await(() -> height == 101, "Unguarded native action on load");
        accessibleShare(true);
        for (int i = 2; i <= 10; i++) {
            final int expected = 100 + i;
            tap(100, 170);
            await(() -> height == expected, "Invalid native payload accepted: " + i);
        }
        tap(100, 170);
        runOnMainSync(() -> { surfaces.setPaused(true); surfaces.setPaused(false); });
        await(() -> height == 111, "Paused card retained activation");
        tap(100, 170);
        await(() -> height == 112, "Native request ID bounds or duplicate action");
        expectBrowser("https://example.test/maximum");
        check(host.external.isEmpty(), "Native guard dispatched an extra action");
    }

    @SuppressWarnings("deprecation")
    private void network() throws Exception {
        JSONObject offline = fixture("offline", false);
        mount(11, offline);
        await(() -> height == 171, "Offline document loaded a network resource");
        offline.remove("web");
        mount(12, offline);
        await(() -> height == 171, "Missing web flag did not default to offline");
        check(legacy.open("24\n" + fixture("web", true)), "Snapshot not queued");
        await(() -> rejectedSnapshot, "Connected snapshot should be rejected");
        check(!green(305, 240), "Offline and connected first-paint signals overlap");
        mount(13, fixture("web", true));
        await(() -> green(305, 240), "Connected fixture not painted");
        tap(65, 120);
        await(() -> !host.external.isEmpty(), "Action channel waited for slow scripts", 4000);
        Intent share = host.external.remove().getParcelableExtra(Intent.EXTRA_INTENT);
        check("before load".equals(share.getStringExtra(Intent.EXTRA_TEXT)), "Unexpected early action");
        await(() -> height == 172, "HTTPS asset, script, media, WSS, fetch, cookie, CORS or TLS policy", 18000);
        check(errors == 1, "Slow script caused a fallback");
    }

    private int edge(Bitmap screen, int start, int end, boolean stripe) {
        int x = Math.round(305 * density);
        for (int y = Math.round(start * density); y < Math.round(end * density); y++) {
            int pixel = screen.getPixel(x, y);
            if (stripe ? Color.red(pixel) > 200 && Color.green(pixel) < 40
                    : Color.green(pixel) > 140 && Color.red(pixel) < 40) return y;
        }
        throw new AssertionError("Missing " + (stripe ? "document stripe" : "neighbor"));
    }

    // A View draw can be submitted while the previous buffer is still on
    // screen. Fence the moving panel's own transaction and sample only once.
    // Polling until the pixels match would hide the second move animation.
    private void awaitPanelFrame(int clipTop) throws Exception {
        CountDownLatch committed = new CountDownLatch(1);
        runOnMainSync(() -> {
            for (View root : WindowInspector.getGlobalWindowViews()) {
                if (!(root.getLayoutParams() instanceof WindowManager.LayoutParams)) continue;
                WindowManager.LayoutParams params = (WindowManager.LayoutParams) root.getLayoutParams();
                if (params.type == WindowManager.LayoutParams.TYPE_APPLICATION_PANEL
                        && params.y == Math.round(clipTop * density)) {
                    SurfaceControl.Transaction frame = new SurfaceControl.Transaction();
                    if (Build.VERSION.SDK_INT >= 35) {
                        frame.addTransactionCompletedListener(host.getMainExecutor(), stats -> committed.countDown());
                    } else {
                        frame.addTransactionCommittedListener(host.getMainExecutor(),
                                () -> root.postOnAnimation(committed::countDown));
                    }
                    check(root.getRootSurfaceControl().applyTransactionOnDraw(frame), "Panel frame not queued");
                    root.invalidate();
                    return;
                }
            }
        });
        check(committed.await(2, TimeUnit.SECONDS), "No panel frame at " + clipTop);
    }

    private void movingCard(JSONObject neighbor) throws Exception {
        // The first button count arms the wrapper resize sentinel until the next tap.
        tap(70, 120);
        await(() -> height == 201, "Could not arm motion fixture");
        Bitmap initial = getUiAutomation().takeScreenshot();
        int anchor = edge(initial, 315, 350, false);
        int offset = edge(initial, 150, 210, true) - Math.round(100 * density);
        initial.recycle();
        drag = 0;
        long down = SystemClock.uptimeMillis();
        pointer(down, MotionEvent.ACTION_DOWN, 265, 200);
        for (int i = 1; i <= 24; i++) {
            int top = 100 - i;
            int hidden = i % 2 == 0 ? 0 : 36;
            JSONArray batch = new JSONArray(item(7, top, 300, hidden, false));
            check(surfaces.update(batch.put(neighbor).toString()), "Moving batch rejected");
            awaitPanelFrame(top + hidden);
            waitForIdleSync();
            pointer(down, MotionEvent.ACTION_MOVE, 265, 200);
            Bitmap screen = getUiAutomation().takeScreenshot();
            try {
                int actual = edge(screen, 140, 210, true) - offset;
                int clip = edge(screen, 60, 150, false);
                check(Math.abs(actual - Math.round(top * density)) <= 1,
                        "Document drift at " + i + ": " + actual + " vs " + Math.round(top * density) + ", clip " + clip);
                check(Math.abs(clip - Math.round((top + hidden) * density)) <= 1, "Clip drift at " + i + ": " + clip);
                check(height == 201, "Viewport resized or document reloaded at " + i);
                check(Math.abs(edge(screen, 315, 350, false) - anchor) <= 1, "Neighbor moved at " + i);
                check(drag == 0, "Stationary finger dragged chat at " + i);
            } finally { screen.recycle(); }
        }
        pointer(down, MotionEvent.ACTION_UP, 265, 200);
        tap(70, 96);
        await(() -> height == 202, "Moving card lost button state");
    }

    private void test() throws Exception {
        check("org.jcode.mobile.inlinehtmltests".equals(getTargetContext().getPackageName()), "Not test UID");
        host = (InlineHtmlTestActivity)startActivitySync(new Intent(getTargetContext(), InlineHtmlTestActivity.class)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        await(this::hostFocused, "Host lacks focus");
        density = host.getResources().getDisplayMetrics().density;
        host.cards = surfaces = new InlineHtmlSurfaces(host, host.picker, (id, kind, x, y) -> {
            if (kind == 1) {
                if (id == 9 && y != 205) badSize = true;
                width = (int)x;
                height = (int)y;
            }
            if (kind == 2) errors++;
            if (kind == 3) {
                drag += y;
                if (moveWithDrag) {
                    int delta = Math.round(drag);
                    try { surfaces.update(item(id, 90 + delta, 300, 22 - delta, false)); }
                    catch (Exception invalid) { throw new AssertionError(invalid); }
                }
            }
        });
        JSONArray sliver = new JSONArray(item(7, 120, 300, 0, true));
        sliver.getJSONObject(0).put("clip", new JSONArray().put(20).put(319.99).put(300).put(0.01));
        check(surfaces.update(sliver.toString()), "Insert not queued");
        check(surfaces.update(item(7, 100, 300, 0, false)), "Immediate move not queued");
        await(() -> Math.abs(width - 300) <= 1 && height == 200, "Wrapper size");
        await(() -> green(265, 106), "Panel did not draw at native window coordinates");
        check(hostFocused(), "Page autofocus stole native focus");
        tap(70, 120);
        await(() -> height == 201, "First tap was lost");
        surfaces.update(item(7, 90, 300, 22, false));
        await(() -> !green(265, 106) && green(265, 118), "Clip did not track frame");
        tap(70, 120);
        await(() -> height == 202, "Clipped tap or state retention");
        gesture(30, 160, 208, 160);
        await(() -> height > 380 && height <= 400, "Range input");
        check(drag == 0, "Slider scrolled chat");
        moveWithDrag = true;
        gesture(265, 250, 265, 160);
        await(() -> Math.abs(drag + 90) < 2 && !green(265, 250), "Moving panel drag sign or density");
        moveWithDrag = false;
        surfaces.update(item(7, 90, 300, 22, false));
        await(() -> green(265, 250) && hostFocused(), "Drag retained focus");
        tap(70, 210);
        await(() -> !hostFocused(), "Editor focus on first touch");
        if (Build.VERSION.SDK_INT >= 30 && Settings.Secure.getInt(host.getContentResolver(),
                "show_ime_with_hard_keyboard", 0) != 0) await(this::imeVisible, "Web keyboard");
        sendKeyDownUpSync(KeyEvent.KEYCODE_A);
        await(() -> height == 401, "Web editor typing");
        tap(70, 100);
        await(this::hostFocused, "Outside touch did not return focus");
        check(height == 401, "Hidden content handled a tap");
        runOnMainSync(() -> { surfaces.setPaused(true); surfaces.setPaused(false); });
        surfaces.update(item(7, 90, 280, 22, false));
        await(() -> Math.abs(width - 280) <= 1 && height == 401, "Resize reset document");
        tap(70, 120);
        await(() -> height == 203, "Button count lost across resize");
        tap(180, 120);
        await(() -> height == 1000, "Tall content not reported");
        drag = 0;
        gesture(260, 150, 260, 235);
        await(() -> Math.abs(drag - 85) < 2, "Top edge did not hand off to chat");
        drag = 0;
        gesture(260, 255, 260, 145);
        await(() -> height > 1000, "Native page did not scroll");
        check(drag == 0 && errors == 0, "Page scroll leaked into chat or card failed");
        surfaces.update("[]");
        await(() -> !green(265, 160) && hostFocused(), "Empty list retained panel");
        surfaces.update(item(8, 100, 300, 0, false));
        await(() -> errors == 1, "Missing source did not fall back");
        surfaces.update(item(7, 100, 300, 0, true));
        await(() -> height == 200 && green(265, 160), "Reappearance did not create fresh page");
        JSONArray pair = new JSONArray(item(7, 100, 300, 0, false));
        JSONObject second = new JSONArray(item(9, 330, 300, 0, true)).getJSONObject(0);
        second.getJSONObject("source").put("document", "<meta name=viewport content='width=device-width,initial-scale=1'>"
                + "<title>jc-size:300:65536</title><body style='background:#00bb77'>"
                + "<script>setTimeout(()=>document.title='jc-size:1:123',60);"
                + "setTimeout(()=>document.title='jc-size:'+innerWidth+':205',150)</script>");
        surfaces.update(pair.put(second).toString());
        await(() -> height == 205 && green(265, 390), "Second card did not report size or paint");
        check(!badSize && green(265, 160), "Invalid title accepted or existing card lost");
        if (Build.VERSION.SDK_INT >= 34) {
            second.remove("source");
            movingCard(second);
        }
        surfaces.update(item(9, 330, 300, 0, false));
        await(() -> !green(265, 160), "Omitted panel was not removed");

        host.reader = legacy = new InlineHtml(host, host.picker, (id, bytes) -> {
            if (id == 23) snapshot = bytes != null && bytes.length > 0;
            if (id == 24) rejectedSnapshot = bytes == null;
            if (id == 25 && bytes != null) {
                Bitmap frame = BitmapFactory.decodeByteArray(bytes, 0, bytes.length);
                int color = frame.getPixel(390, 300);
                frame.recycle();
                isolatedSnapshot = Color.green(color) > 140 && Color.red(color) < 40;
            }
        });
        check(legacy.open("23\n" + source()), "Snapshot request rejected");
        await(() -> snapshot, "Legacy snapshot");
        check(legacy.open("0\n" + source().put("document", "<body style='background:#ddd'>Reader")),
                "Reader request rejected");
        await(() -> !hostFocused() && !green(265, 390), "Legacy reader did not cover panel");
        sendKeyDownUpSync(KeyEvent.KEYCODE_BACK);
        await(() -> hostFocused() && green(265, 390), "Reader dismissal lost panel");
        actions();
        nativeGuard();
        network();
        runOnMainSync(surfaces::closeAll);
        check(!surfaces.update("[]"), "Closed host accepted work");
        await(() -> !green(305, 240), "Close leaked panel");
    }

    @Override public void onCreate(Bundle args) { super.onCreate(args); port = args.getString("port"); start(); }
    @Override public void onStart() {
        Bundle result = new Bundle();
        try {
            test();
            result.putString("result", "PASS");
        } catch (Throwable error) {
            result.putString("failure", Log.getStackTraceString(error));
        } finally {
            runOnMainSync(() -> {
                if (surfaces != null) surfaces.closeAll();
                if (legacy != null) legacy.closeAll();
                if (host != null) host.finish();
            });
        }
        finish(result.containsKey("failure") ? Activity.RESULT_CANCELED : Activity.RESULT_OK, result);
    }
}
