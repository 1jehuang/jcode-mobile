package org.jcode.mobile;

import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.graphics.Rect;
import android.net.Uri;
import android.os.Bundle;
import android.os.SystemClock;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.accessibility.AccessibilityNodeInfo;
import android.view.accessibility.AccessibilityNodeProvider;
import android.webkit.WebMessage;
import android.webkit.WebMessagePort;
import android.webkit.WebView;
import java.net.URI;
import java.net.URISyntaxException;
import java.nio.charset.StandardCharsets;
import java.util.List;
import java.util.function.Predicate;
import org.json.JSONException;
import org.json.JSONObject;

/** One main-frame port and one activation at a time, scoped to a live preview. */
final class InlineHtmlActions extends WebMessagePort.WebMessageCallback {
    private final Activity activity;
    private final WebView web;
    private final Predicate<String> draft;
    private WebMessagePort port;
    private Nodes nodes;
    private boolean paused;
    private boolean tapping;
    private float downX, downY;
    private long activation;
    private int pressedKey;

    InlineHtmlActions(Activity activity, WebView web, Predicate<String> draft) {
        this.activity = activity;
        this.web = web;
        this.draft = draft;
        int slop = ViewConfiguration.get(activity).getScaledTouchSlop();
        web.setFilterTouchesWhenObscured(true);
        web.setOnTouchListener((view, event) -> {
            int action = event.getActionMasked();
            if (action == MotionEvent.ACTION_DOWN) {
                reset();
                tapping = true;
                downX = event.getX();
                downY = event.getY();
            } else if (action == MotionEvent.ACTION_CANCEL || event.getPointerCount() != 1
                    || Math.abs(event.getX() - downX) > slop || Math.abs(event.getY() - downY) > slop) {
                reset();
            } else if (tapping && action == MotionEvent.ACTION_UP) {
                tapping = false;
                activation = event.getEventTime();
            }
            return false;
        });
    }

    void key(KeyEvent event) {
        int key = event.getKeyCode();
        if (event.getAction() == KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0) {
            reset();
            if (key == KeyEvent.KEYCODE_ENTER || key == KeyEvent.KEYCODE_NUMPAD_ENTER
                    || key == KeyEvent.KEYCODE_SPACE || key == KeyEvent.KEYCODE_DPAD_CENTER) {
                pressedKey = key;
                activation = event.getEventTime();
            }
        } else if (event.getAction() == KeyEvent.ACTION_UP && pressedKey != 0 && key == pressedKey) {
            // A Space click can arrive on keyup. Never rearm a consumed keydown.
            pressedKey = 0;
            activation = event.isCanceled() ? 0 : event.getEventTime();
        }
    }

    // Accessibility services click Chromium's virtual nodes without producing
    // a touch or key. Forward its entire tree and never arm on focus alone.
    AccessibilityNodeProvider accessibility(AccessibilityNodeProvider source) {
        if (nodes == null || nodes.source != source) nodes = new Nodes(source);
        return nodes;
    }

    private final class Nodes extends AccessibilityNodeProvider {
        final AccessibilityNodeProvider source;
        Nodes(AccessibilityNodeProvider source) { this.source = source; }
        @Override public AccessibilityNodeInfo createAccessibilityNodeInfo(int id) {
            return source.createAccessibilityNodeInfo(id);
        }
        @Override public AccessibilityNodeInfo findFocus(int focus) { return source.findFocus(focus); }
        @Override public List<AccessibilityNodeInfo> findAccessibilityNodeInfosByText(String text, int id) {
            return source.findAccessibilityNodeInfosByText(text, id);
        }
        @Override public void addExtraDataToAccessibilityNodeInfo(int id, AccessibilityNodeInfo info,
                String key, Bundle args) { source.addExtraDataToAccessibilityNodeInfo(id, info, key, args); }

        @Override public boolean performAction(int id, int action, Bundle args) {
            if (action != AccessibilityNodeInfo.ACTION_CLICK) return source.performAction(id, action, args);
            reset();
            boolean eligible = id != HOST_VIEW_ID && visibleControl(id);
            boolean handled = source.performAction(id, action, args);
            if (eligible && handled) activation = SystemClock.uptimeMillis();
            return handled;
        }

        @SuppressWarnings("deprecation") // Recycle nodes on Android < 33.
        private boolean visibleControl(int id) {
            AccessibilityNodeInfo node = source.createAccessibilityNodeInfo(id);
            if (node == null) return false;
            try {
                if (!node.isAccessibilityFocused() || !node.isVisibleToUser()
                        || !node.isEnabled() || !node.isClickable()) return false;
                // Screen bounds must intersect the window clip, not just the
                // (possibly scrolled and translated) WebView's full viewport.
                Rect clip = new Rect(), bounds = new Rect();
                if (!web.getGlobalVisibleRect(clip)) return false;
                int[] origin = new int[2];
                web.getRootView().getLocationOnScreen(origin);
                clip.offset(origin[0], origin[1]);
                node.getBoundsInScreen(bounds);
                return Rect.intersects(clip, bounds);
            } finally { node.recycle(); }
        }
    }

    void reset() {
        activation = 0;
        pressedKey = 0;
        tapping = false;
    }

    void setPaused(boolean value) {
        paused = value;
        reset();
    }

    // The sandbox independently requires a trusted synchronous click or key.
    // Also require recent native input on this very view, including for <input type=file>.
    boolean consumeGesture() {
        long age = SystemClock.uptimeMillis() - activation;
        boolean fresh = activation != 0 && age >= 0 && age <= 1500;
        reset();
        return fresh && !paused
                && !activity.isFinishing() && !activity.isDestroyed()
                // On a first tap focus can still be moving to the child panel.
                && (web.hasWindowFocus() || activity.hasWindowFocus())
                && web.isShown() && web.getWindowVisibility() == View.VISIBLE
                && web.getGlobalVisibleRect(new Rect());
    }

    void connect() {
        // Only called on the initial, pinned data: document. postWebMessage
        // addresses its main frame, whose opaque origin requires Uri.EMPTY.
        try {
            WebMessagePort[] pair = web.createWebMessageChannel();
            port = pair[0];
            port.setWebMessageCallback(this);
            web.postWebMessage(new WebMessage("jcode:actions", new WebMessagePort[]{pair[1]}), Uri.EMPTY);
        } catch (RuntimeException unavailable) {
            // A provider without message ports may still display a preview.
            close();
        }
    }

    @Override public void onMessage(WebMessagePort sender, WebMessage message) {
        if (port == null) return;
        String json = message.getData();
        // A UTF-8 byte can expand to at most six escaped JSON characters.
        if (json == null || json.length() > 4096 * 6 + 128) return;
        try {
            JSONObject request = new JSONObject(json);
            Object id = request.opt("id"), action = request.opt("action"), value = request.opt("value");
            if (!(id instanceof Integer) || (int)id < 1) return;
            boolean ok = consumeGesture() && action instanceof String && value instanceof String
                    && perform((String)action, (String)value);
            sender.postMessage(new WebMessage("{\"id\":" + id + ",\"ok\":" + ok + "}"));
        } catch (JSONException | IllegalStateException ignored) { /* Malformed or already closed. */ }
    }

    private boolean perform(String action, String value) {
        if (value.trim().isEmpty() || value.getBytes(StandardCharsets.UTF_8).length > 4096) return false;
        try {
            switch (action) {
                case "openURL":
                    URI url = new URI(value).parseServerAuthority();
                    if (!("https".equalsIgnoreCase(url.getScheme()) || "http".equalsIgnoreCase(url.getScheme()))
                            || url.getHost() == null || url.getRawUserInfo() != null || url.getPort() > 65535
                            || Uri.decode(value).chars().anyMatch(Character::isISOControl)) return false;
                    activity.startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(value).normalizeScheme())
                            .addCategory(Intent.CATEGORY_BROWSABLE));
                    return true;
                case "copyToClipboard":
                    ClipboardManager clipboard = activity.getSystemService(ClipboardManager.class);
                    if (clipboard == null) return false;
                    clipboard.setPrimaryClip(ClipData.newPlainText("Jcode", value));
                    return true;
                case "share":
                    Intent share = new Intent(Intent.ACTION_SEND).setType("text/plain")
                            .putExtra(Intent.EXTRA_TEXT, value);
                    activity.startActivity(Intent.createChooser(share, "Share"));
                    return true;
                case "sendPrompt":
                    return draft.test(value);
                default:
                    return false;
            }
        } catch (RuntimeException | URISyntaxException | LinkageError unavailable) {
            return false;
        }
    }

    void close() {
        reset();
        WebMessagePort channel = port;
        port = null;
        if (channel == null) return;
        try { channel.close(); }
        catch (IllegalStateException ignored) { /* Renderer already gone. */ }
    }
}
