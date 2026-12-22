package org.jcode.mobile;

import android.app.Activity;
import android.app.Dialog;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.os.Handler;
import android.os.Looper;
import android.text.TextUtils;
import android.util.Base64;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
import android.view.accessibility.AccessibilityNodeProvider;
import android.webkit.*;
import android.widget.Button;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ProgressBar;
import android.widget.TextView;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import org.json.JSONObject;

/** Rust supplies a connected sandbox for live views and an offline one for snapshots. */
final class InlineHtml {
    interface Result { void frame(long id, byte[] png); }
    private static native boolean nativeHtmlDraft(String text);
    private final Activity activity;
    private final InlineHtmlPicker picker;
    private final Result result;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final ArrayList<Reader> active = new ArrayList<>();
    private boolean closed, paused;

    InlineHtml(Activity activity, InlineHtmlPicker picker, Result result) {
        this.activity = activity;
        this.picker = picker;
        this.result = result;
    }

    static boolean available() {
        try { return WebView.getCurrentWebViewPackage() != null; }
        catch (RuntimeException unavailable) { return false; }
    }

    // Do not wait for the UI thread from a GPUI paint or input callback.
    boolean open(String payload) {
        if (payload == null || payload.length() > 2500000) return false;
        int split = payload.indexOf('\n');
        if (split <= 0) return false;
        final long id;
        try { id = Long.parseLong(payload.substring(0, split)); }
        catch (NumberFormatException invalid) { return false; }
        return main.post(() -> {
            if (closed || activity.isFinishing() || activity.isDestroyed()) {
                if (id != 0) result.frame(id, null);
                return;
            }
            if (id == 0) for (Reader reader : active) if (reader.id == 0) return;
            Reader reader = new Reader(id);
            active.add(reader);
            try {
                JSONObject source = new JSONObject(payload.substring(split + 1));
                boolean connected = Boolean.TRUE.equals(source.opt("web"));
                // Snapshots must also have Rust's offline CSP (including WebSockets).
                if (id != 0 && connected) reader.dispose(null);
                else reader.load(source.getString("title"), source.getString("document"), connected);
            } catch (Exception invalid) { reader.dispose(null); }
        });
    }

    void setPaused(boolean value) {
        if (paused == value) return;
        paused = value;
        for (Reader reader : active) if (reader.id == 0) reader.pauseWeb(value);
    }

    void closeAll() {
        closed = true;
        for (Reader reader : new ArrayList<>(active)) reader.dispose(null);
    }

    /** Shared by the reader, snapshots and clipped inline surfaces. */
    abstract static class Page extends WebViewClient {
        WebView web;
        private String initialUrl;
        private InlineHtmlActions actions;
        private InlineHtmlPicker files;
        boolean connected;
        abstract void failed();
        void receivedTitle(String title) {}
        void ready() {}
        void drafted() {}

        @SuppressWarnings("deprecation")
        final void createWeb(Activity activity, InlineHtmlPicker picker, boolean network) {
            web = new WebView(activity) {
                // Chromium can handle a key before View.OnKeyListener sees it.
                @Override public boolean dispatchKeyEvent(KeyEvent event) {
                    if (actions != null) actions.key(event);
                    return super.dispatchKeyEvent(event);
                }
                @Override public AccessibilityNodeProvider getAccessibilityNodeProvider() {
                    AccessibilityNodeProvider nodes = super.getAccessibilityNodeProvider();
                    return actions == null || nodes == null ? nodes : actions.accessibility(nodes);
                }
                @Override public void onWindowFocusChanged(boolean focused) {
                    if (!focused) clearGesture();
                    super.onWindowFocusChanged(focused);
                }
            };
            files = picker; // null for non-interactive snapshots
            connected = network && picker != null;
            if (picker != null) actions = new InlineHtmlActions(activity, web, text -> {
                if (!nativeHtmlDraft(text)) return false;
                web.post(this::drafted); // Allow the port to acknowledge before dismissing a reader.
                return true;
            });
            WebSettings settings = web.getSettings();
            settings.setBlockNetworkLoads(!connected);
            settings.setCacheMode(WebSettings.LOAD_NO_CACHE);
            settings.setAllowContentAccess(false);
            settings.setAllowFileAccess(false);
            settings.setAllowFileAccessFromFileURLs(false);
            settings.setAllowUniversalAccessFromFileURLs(false);
            settings.setDomStorageEnabled(false);
            settings.setGeolocationEnabled(false);
            settings.setJavaScriptCanOpenWindowsAutomatically(false);
            settings.setSupportMultipleWindows(true); // New window requests are denied below.
            settings.setMediaPlaybackRequiresUserGesture(true);
            settings.setMixedContentMode(WebSettings.MIXED_CONTENT_NEVER_ALLOW);
            settings.setTextZoom(100);
            settings.setJavaScriptEnabled(true);
            CookieManager.getInstance().setAcceptThirdPartyCookies(web, false);
            web.setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS);
            web.setWebViewClient(this);
            web.setWebChromeClient(new WebChromeClient() {
                @Override public void onReceivedTitle(WebView view, String title) { receivedTitle(title); }
                // Chromium's default logger includes the whole data URL, even
                // for benign warnings. Keep all preview content out of logcat.
                @Override public boolean onConsoleMessage(ConsoleMessage message) { return true; }
                @Override public void onPermissionRequest(PermissionRequest request) { request.deny(); }
                @Override public boolean onShowFileChooser(WebView view, ValueCallback<android.net.Uri[]> callback,
                        FileChooserParams params) {
                    if (view == web && actions != null && actions.consumeGesture()) files.show(view, callback, params);
                    else callback.onReceiveValue(null);
                    return true;
                }
            });
            web.setDownloadListener((url, agent, disposition, mime, size) -> {});
            web.setOnLongClickListener(view -> true);
        }

        final void loadDocument(String document) {
            // A data URL never grants an HTTP or file origin. Rust supplies the
            // immutable sandbox and escapes the source into the opaque srcdoc.
            String data = Base64.encodeToString(document.getBytes(StandardCharsets.UTF_8), Base64.NO_WRAP);
            String mime = "text/html;charset=utf-8";
            initialUrl = "data:" + mime + ";base64," + data;
            web.loadData(data, mime, "base64");
        }

        @Override public final void onPageStarted(WebView view, String url, Bitmap icon) {
            // Never keep a port or picker for a second main-frame navigation.
            if (view == web && (initialUrl == null || !initialUrl.equals(url))) failed();
        }
        @Override public final void onPageCommitVisible(WebView view, String url) {
            // Do not wait for slow subresources to make a live page interactive.
            if (actions != null) committed(view, url);
        }
        @Override public final void onPageFinished(WebView view, String url) {
            committed(view, url); // Fallback for providers without a visible-commit callback.
        }
        private void committed(WebView view, String url) {
            if (view != web || initialUrl == null) return;
            if (!initialUrl.equals(url) || !initialUrl.equals(view.getUrl())) {
                failed();
                return;
            }
            initialUrl = null;
            if (actions != null) actions.connect();
            ready();
        }
        final void pauseWeb(boolean paused) {
            if (actions != null) actions.setPaused(paused);
            if (paused) web.onPause(); else web.onResume();
        }
        final void clearGesture() {
            if (actions != null) actions.reset();
        }

        @Override public final boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
            return true;
        }
        @Override public final WebResourceResponse shouldInterceptRequest(WebView view, WebResourceRequest request) {
            String url = request.getUrl().toString();
            if (url.startsWith("data:") || url.equals("about:srcdoc") || url.equals("about:blank")) return null;
            // Let Chromium enforce TLS, CORS and cookies. No native URL loader.
            if (connected && !request.isForMainFrame() && (url.startsWith("https:") || url.startsWith("wss:"))) return null;
            return new WebResourceResponse("text/plain", "utf-8", new ByteArrayInputStream(new byte[0]));
        }
        @Override public final boolean onRenderProcessGone(WebView view, RenderProcessGoneDetail detail) {
            failed();
            return true;
        }
        final void destroyWeb() {
            if (web == null) return;
            if (actions != null) actions.close();
            if (files != null) files.cancel(web);
            initialUrl = null;
            if (web.getParent() instanceof ViewGroup) ((ViewGroup)web.getParent()).removeView(web);
            web.destroy();
            web = null;
        }
    }

    private final class Reader extends Page {
        final long id;
        Dialog dialog;
        ProgressBar progress;
        boolean finished;
        final Runnable timeout = () -> dispose(null);
        Reader(long id) { this.id = id; }

        @Override void failed() { dispose(null); }
        @Override void drafted() { dispose(null); }
        void load(String title, String document, boolean network) {
            createWeb(activity, id == 0 ? picker : null, network);
            if (id == 0) {
                present(title);
            } else {
                // Attach for compositing, but outside the screen and accessibility tree.
                web.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS);
                web.setFocusable(false);
                web.setTranslationX(-4096);
                int width = Math.min(1560, Math.round(390 * activity.getResources().getDisplayMetrics().density));
                activity.addContentView(web, new FrameLayout.LayoutParams(width, width * 300 / 390));
                main.postDelayed(timeout, 6000);
            }
            loadDocument(document);
            if (id == 0 && paused) pauseWeb(true);
        }

        void present(String title) {
            dialog = new Dialog(activity, android.R.style.Theme_Material_NoActionBar);
            dialog.requestWindowFeature(Window.FEATURE_NO_TITLE);
            LinearLayout page = new LinearLayout(activity);
            page.setOrientation(LinearLayout.VERTICAL);
            page.setFitsSystemWindows(true);
            LinearLayout bar = new LinearLayout(activity);
            bar.setGravity(Gravity.CENTER_VERTICAL);
            TextView name = new TextView(activity);
            name.setText(title);
            name.setTextSize(16);
            name.setSingleLine();
            name.setEllipsize(TextUtils.TruncateAt.END);
            name.setPadding(Math.round(16 * activity.getResources().getDisplayMetrics().density), 0, 0, 0);
            bar.addView(name, new LinearLayout.LayoutParams(0, -2, 1));
            Button done = new Button(activity, null, android.R.attr.borderlessButtonStyle);
            done.setText("Done");
            done.setOnClickListener(v -> dispose(null));
            bar.addView(done);
            page.addView(bar, new LinearLayout.LayoutParams(-1, -2));
            FrameLayout body = new FrameLayout(activity);
            body.addView(web, new FrameLayout.LayoutParams(-1, -1));
            progress = new ProgressBar(activity);
            progress.setContentDescription("Preparing preview");
            body.addView(progress, new FrameLayout.LayoutParams(-2, -2, Gravity.CENTER));
            page.addView(body, new LinearLayout.LayoutParams(-1, 0, 1));
            dialog.setContentView(page);
            dialog.setOnDismissListener(d -> dispose(null));
            dialog.show();
            dialog.getWindow().setLayout(-1, -1);
        }

        @Override void ready() {
            if (finished) return;
            web.postVisualStateCallback(id, new WebView.VisualStateCallback() {
                @Override public void onComplete(long request) {
                    if (finished) return;
                    if (id == 0) progress.setVisibility(View.GONE);
                    else main.postDelayed(Reader.this::snapshot, 120);
                }
            });
        }
        void snapshot() {
            if (finished) return;
            Bitmap frame = null;
            byte[] bytes = null;
            try {
                if (web.getWidth() > 0 && web.getHeight() > 0) {
                    frame = Bitmap.createBitmap(780, 600, Bitmap.Config.ARGB_8888);
                    Canvas canvas = new Canvas(frame);
                    canvas.scale(780f / web.getWidth(), 600f / web.getHeight());
                    web.draw(canvas);
                    ByteArrayOutputStream output = new ByteArrayOutputStream();
                    if (frame.compress(Bitmap.CompressFormat.PNG, 100, output)) bytes = output.toByteArray();
                }
            } catch (RuntimeException unavailable) {
                // The card can still open the reader if the bitmap failed.
            } finally {
                if (frame != null) frame.recycle();
                dispose(bytes);
            }
        }
        void dispose(byte[] bytes) {
            if (finished) return;
            finished = true;
            active.remove(this);
            main.removeCallbacks(timeout);
            destroyWeb();
            if (dialog != null && dialog.isShowing()) dialog.dismiss();
            if (id != 0) result.frame(id, bytes);
        }
    }
}
