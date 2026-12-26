package org.jcode.mobile;

import android.app.Activity;
import android.graphics.PixelFormat;
import android.graphics.Rect;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.view.Gravity;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewConfiguration;
import android.view.WindowManager.LayoutParams;
import android.view.inputmethod.InputMethodManager;
import android.webkit.WebResourceError;
import android.webkit.WebResourceRequest;
import android.webkit.WebView;
import android.widget.FrameLayout;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.Map;
import java.util.regex.Matcher;
import java.util.regex.Pattern;
import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/** GPUI owns placement and visibility. Android owns the live document and its input. */
final class InlineHtmlSurfaces {
    interface Events { void send(long id, int kind, float x, float y); }
    private static final int SIZE = 1, UNAVAILABLE = 2, DRAG = 3;
    private static final int PASSIVE = LayoutParams.FLAG_NOT_FOCUSABLE | LayoutParams.FLAG_ALT_FOCUSABLE_IM;
    private static final Pattern SIZE_TITLE = Pattern.compile("jc-size:([1-9][0-9]{0,4}):([1-9][0-9]{0,4})");
    private final Activity activity;
    private final InlineHtmlPicker picker;
    private final Events events;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Map<Long, Card> active = new LinkedHashMap<>();
    private boolean paused;
    private volatile boolean closed;

    InlineHtmlSurfaces(Activity activity, InlineHtmlPicker picker, Events events) {
        this.activity = activity;
        this.picker = picker;
        this.events = events;
    }

    boolean update(String json) {
        // Always post, even on main: geometry-only updates depend on earlier insertions.
        return !closed && json != null && json.length() <= 11 * 1024 * 1024
                && main.post(() -> apply(json));
    }

    private void apply(String json) {
        if (closed) return;
        Map<Long, JSONObject> batch = new LinkedHashMap<>();
        try {
            JSONArray items = new JSONArray(json);
            if (items.length() > 4) throw new JSONException("Too many surfaces");
            for (int i = 0; i < items.length(); i++) {
                JSONObject item = items.getJSONObject(i);
                long id = item.getLong("id");
                if (id == 0 || batch.put(id, item) != null) throw new JSONException("Invalid surface id");
            }
        } catch (JSONException invalid) {
            for (Card card : new ArrayList<>(active.values())) card.remove();
            for (long id : batch.keySet()) events.send(id, UNAVAILABLE, 0, 0);
            return;
        }
        for (Card card : new ArrayList<>(active.values())) {
            if (!batch.containsKey(card.id)) card.remove();
        }
        for (Map.Entry<Long, JSONObject> entry : batch.entrySet()) {
            long id = entry.getKey();
            Card card = active.get(id);
            if (card == null) {
                card = new Card(id);
                active.put(id, card);
            }
            try {
                if (activity.isFinishing() || activity.isDestroyed()) card.failed();
                else card.place(entry.getValue());
            } catch (JSONException | RuntimeException | LinkageError unavailable) {
                card.failed();
            }
        }
    }

    void setPaused(boolean value) {
        if (paused == value) return;
        paused = value;
        for (Card card : active.values()) card.setPaused(value);
    }

    void closeAll() {
        closed = true;
        main.removeCallbacksAndMessages(null);
        for (Card card : new ArrayList<>(active.values())) card.remove();
    }

    private static Rect pixels(JSONArray values, float scale) throws JSONException {
        float x = (float)values.getDouble(0), y = (float)values.getDouble(1);
        float width = (float)values.getDouble(2), height = (float)values.getDouble(3);
        if (values.length() != 4 || !(Math.abs(x) <= 65535 && Math.abs(y) <= 65535
                && width > 0 && width <= 65535 && height > 0 && height <= 65535)) {
            throw new JSONException("Invalid surface geometry");
        }
        int left = Math.round(x * scale), top = Math.round(y * scale);
        return new Rect(left, top, left + Math.max(1, Math.round(width * scale)),
                top + Math.max(1, Math.round(height * scale)));
    }

    private final class Card extends InlineHtml.Page {
        final long id;
        final Runnable timeout = this::failed;
        final LayoutParams window = new LayoutParams();
        Clip panel;
        String pendingDocument;
        boolean attached, removed;
        float density;
        int width, height;
        int reportedWidth, reportedHeight;

        Card(long id) { this.id = id; }

        @SuppressWarnings("deprecation") // FLAG_LAYOUT_ATTACHED_IN_DECOR for older Android versions.
        void place(JSONObject item) throws JSONException {
            density = activity.getResources().getDisplayMetrics().density;
            Rect frame = pixels(item.getJSONArray("frame"), density);
            Rect clip = pixels(item.getJSONArray("clip"), density);
            View decor = activity.getWindow().getDecorView();
            if (!attached && pendingDocument == null) {
                JSONObject source = item.getJSONObject("source");
                pendingDocument = source.getString("document");
                connected = Boolean.TRUE.equals(source.opt("web"));
                if (pendingDocument.isEmpty() || !InlineHtml.available()) throw new JSONException("No document");
            }
            // A visible sliver can round to zero pixels. Don't turn that or a
            // one-frame viewport mismatch during resize into permanent fallback.
            if (!clip.intersect(frame) || !clip.intersect(0, 0, decor.getWidth(), decor.getHeight())) {
                if (attached) {
                    focus(false);
                    panel.setVisibility(View.INVISIBLE);
                }
                return;
            }
            if (!attached) {
                createWeb(activity, picker, connected);
                web.setFocusable(false);
                web.setOverScrollMode(View.OVER_SCROLL_NEVER);
                // NativeActivity takes both the main Surface and the input queue. A sibling
                // of NativeContentView cannot reliably draw or receive the first touch.
                // Use a child window exactly the size of the clip, not a screen overlay.
                panel = new Clip();
                window.type = LayoutParams.TYPE_APPLICATION_PANEL;
                window.token = decor.getWindowToken();
                window.gravity = Gravity.TOP | Gravity.LEFT;
                window.format = PixelFormat.TRANSLUCENT;
                window.flags = LayoutParams.FLAG_NOT_TOUCH_MODAL | LayoutParams.FLAG_HARDWARE_ACCELERATED
                        | LayoutParams.FLAG_LAYOUT_ATTACHED_IN_DECOR | PASSIVE;
                window.softInputMode = LayoutParams.SOFT_INPUT_ADJUST_NOTHING;
                // GPUI coordinates are already in the native window, including its safe area.
                if (Build.VERSION.SDK_INT >= 30) window.setFitInsetsTypes(0);
                // GPUI already animates scrolling. A second window animation lags the child translation.
                if (Build.VERSION.SDK_INT >= 34) window.setCanPlayMoveAnimation(false);
            }
            if (width != frame.width() || height != frame.height()) {
                width = frame.width();
                height = frame.height();
                FrameLayout.LayoutParams size = new FrameLayout.LayoutParams(width, height, Gravity.TOP | Gravity.LEFT);
                if (!attached) panel.addView(web, size);
                else web.setLayoutParams(size);
            }
            web.setTranslationX(frame.left - clip.left);
            web.setTranslationY(frame.top - clip.top);
            panel.setVisibility(View.VISIBLE);
            if (attached && window.x == clip.left && window.y == clip.top
                    && window.width == clip.width() && window.height == clip.height()) return;
            window.x = clip.left;
            window.y = clip.top;
            window.width = clip.width();
            window.height = clip.height();
            if (attached) {
                activity.getWindowManager().updateViewLayout(panel, window);
            } else {
                activity.getWindowManager().addView(panel, window);
                attached = true;
                loadDocument(pendingDocument);
                pendingDocument = null;
                setPaused(paused);
            }
        }

        @Override void receivedTitle(String title) {
            if (removed || title == null) return;
            Matcher match = SIZE_TITLE.matcher(title);
            if (!match.matches()) return;
            int w = Integer.parseInt(match.group(1)), h = Integer.parseInt(match.group(2));
            // Discard a late report for the previous viewport after rotation/resizing.
            if (w > 65535 || h > 65535 || Math.abs(w - width / density) > 1
                    || (reportedWidth == w && reportedHeight == h)) return;
            reportedWidth = w;
            reportedHeight = h;
            main.removeCallbacks(timeout);
            events.send(id, SIZE, w, h);
        }

        @Override public void onReceivedError(WebView view, WebResourceRequest request, WebResourceError error) {
            if (request.isForMainFrame()) failed();
        }
        @Override void drafted() { focus(false); }
        @Override void failed() {
            if (removed) return;
            remove();
            events.send(id, UNAVAILABLE, 0, 0);
        }
        void remove() {
            if (removed) return;
            removed = true;
            active.remove(id);
            main.removeCallbacks(timeout);
            if (attached) activity.getWindowManager().removeViewImmediate(panel);
            destroyWeb();
        }

        void setPaused(boolean value) {
            if (!attached) return;
            pauseWeb(value);
            if (value) {
                main.removeCallbacks(timeout);
                focus(false);
            } else if (!connected && reportedWidth == 0) {
                // An external parser-blocking script can delay DOMContentLoaded
                // (and the first size report) without a broken preview.
                main.postDelayed(timeout, 8000);
            }
        }

        void focus(boolean value) {
            if (!value) clearGesture();
            boolean focused = (window.flags & LayoutParams.FLAG_NOT_FOCUSABLE) == 0;
            if (removed || focused == value) return;
            // Never let page autofocus summon an IME or displace GPUI's editor on mount.
            web.setFocusable(value);
            web.setFocusableInTouchMode(value);
            if (value) window.flags = (window.flags & ~PASSIVE) | LayoutParams.FLAG_WATCH_OUTSIDE_TOUCH;
            else window.flags = (window.flags & ~LayoutParams.FLAG_WATCH_OUTSIDE_TOUCH) | PASSIVE;
            activity.getWindowManager().updateViewLayout(panel, window);
        }

        private final class Clip extends FrameLayout {
            final int slop = ViewConfiguration.get(activity).getScaledTouchSlop();
            float startX, startY, lastY;
            boolean deciding, dragging, canUp, canDown, tapped;

            Clip() { super(activity); }

            // On a quick first tap Chromium can ask for the IME before Android
            // serves this newly focusable window. Retry only a tapped editor.
            @Override public void onWindowFocusChanged(boolean focused) {
                super.onWindowFocusChanged(focused);
                if (focused && tapped) postOnAnimation(this::showEditor);
            }
            void showEditor() {
                if (removed || !tapped || !web.hasWindowFocus()) return;
                tapped = false;
                if (!web.hasFocus() || !web.onCheckIsTextEditor()) return;
                WebView.HitTestResult hit = web.getHitTestResult();
                if (hit == null || hit.getType() != WebView.HitTestResult.EDIT_TEXT_TYPE) return;
                InputMethodManager ime = activity.getSystemService(InputMethodManager.class);
                if (ime != null && ime.isActive(web)) ime.showSoftInput(web, InputMethodManager.SHOW_IMPLICIT);
            }

            @Override public boolean dispatchTouchEvent(MotionEvent event) {
                if (removed) return false;
                int action = event.getActionMasked();
                if (action == MotionEvent.ACTION_OUTSIDE) {
                    focus(false);
                    return false;
                }
                // Screen coordinates remain stable while GPUI moves this very window.
                float x = event.getRawX(), y = event.getRawY();
                if (action == MotionEvent.ACTION_DOWN) {
                    tapped = false;
                    focus(true);
                    startX = x;
                    lastY = startY = y;
                    deciding = true;
                    dragging = false;
                    canUp = web.canScrollVertically(-1);
                    canDown = web.canScrollVertically(1);
                }
                if (action == MotionEvent.ACTION_POINTER_DOWN) deciding = false;
                if (action == MotionEvent.ACTION_MOVE && deciding) {
                    float dx = Math.abs(x - startX), dy = Math.abs(y - startY);
                    if (Math.max(dx, dy) > slop) {
                        deciding = false;
                        // Commit once per gesture. Horizontal controls and page scrolling
                        // keep the original event stream, even after reaching an edge.
                        dragging = dy > dx && !(y > startY ? canUp : canDown);
                        if (dragging) {
                            MotionEvent cancel = MotionEvent.obtain(event);
                            cancel.setAction(MotionEvent.ACTION_CANCEL);
                            super.dispatchTouchEvent(cancel);
                            cancel.recycle();
                            focus(false);
                        }
                    }
                }
                if (!dragging) {
                    boolean handled = super.dispatchTouchEvent(event);
                    if (handled && deciding && action == MotionEvent.ACTION_UP) {
                        tapped = true;
                        postOnAnimation(this::showEditor);
                    }
                    return handled;
                }
                if (action == MotionEvent.ACTION_MOVE && lastY != y) {
                    events.send(id, DRAG, 0, (y - lastY) / density);
                    lastY = y;
                }
                return true;
            }
        }
    }
}
