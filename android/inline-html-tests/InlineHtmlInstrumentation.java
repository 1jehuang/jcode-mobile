package org.jcode.mobile;

import android.app.Activity;
import android.app.Instrumentation;
import android.app.NativeActivity;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.Color;
import android.os.Build;
import android.os.Bundle;
import android.os.SystemClock;
import android.provider.Settings;
import android.util.Log;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.WindowInsets;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.BooleanSupplier;
import org.json.JSONArray;
import org.json.JSONObject;

/** Real WebView, WebChromeClient, WindowManager and injected touchscreen on a clean test UID. */
public final class InlineHtmlInstrumentation extends Instrumentation {
    private Activity host;
    private InlineHtmlSurfaces surfaces;
    private InlineHtml legacy;
    private float density;
    private volatile int width, height, errors;
    private volatile float drag;
    private volatile boolean snapshot, moveWithDrag, badSize;

    private static void check(boolean condition, String message) {
        if (!condition) throw new AssertionError(message);
    }
    private void await(BooleanSupplier condition, String message) {
        long deadline = SystemClock.uptimeMillis() + 9000;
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
                + "onresize=size;onscroll=()=>{if(h>=1000){h=1000+Math.round(scrollY);size()}}</script>"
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

    private void test() throws Exception {
        check("org.jcode.mobile.inlinehtmltests".equals(getTargetContext().getPackageName()), "Not test UID");
        host = startActivitySync(new Intent(getTargetContext(), NativeActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        await(this::hostFocused, "Host lacks focus");
        density = host.getResources().getDisplayMetrics().density;
        surfaces = new InlineHtmlSurfaces(host, (id, kind, x, y) -> {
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
        surfaces.update(item(9, 330, 300, 0, false));
        await(() -> !green(265, 160), "Omitted panel was not removed");

        legacy = new InlineHtml(host, (id, bytes) -> snapshot = id == 23 && bytes != null && bytes.length > 0);
        check(legacy.open("23\n" + source()), "Snapshot request rejected");
        await(() -> snapshot, "Legacy snapshot");
        check(legacy.open("0\n" + source().put("document", "<body style='background:#ddd'>Reader")),
                "Reader request rejected");
        await(() -> !hostFocused() && !green(265, 390), "Legacy reader did not cover panel");
        sendKeyDownUpSync(KeyEvent.KEYCODE_BACK);
        await(() -> hostFocused() && green(265, 390), "Reader dismissal lost panel");
        runOnMainSync(surfaces::closeAll);
        check(!surfaces.update("[]"), "Closed host accepted work");
        await(() -> !green(265, 390), "Close leaked panel");
    }

    @Override public void onCreate(Bundle args) { super.onCreate(args); start(); }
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
