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
import android.view.View;
import android.view.ViewGroup;
import android.view.Window;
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

/** A fresh offline WebView per document. No JS bridge, native URL loader,
 * persistent origin or web permissions. */
final class InlineHtml {
    interface Result { void frame(long id, byte[] png); }
    private final Activity activity;
    private final Result result;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final ArrayList<Reader> active = new ArrayList<>();
    private boolean closed;

    InlineHtml(Activity activity, Result result) {
        this.activity = activity;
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
                reader.load(source.getString("title"), source.getString("document"));
            } catch (Exception invalid) { reader.dispose(null); }
        });
    }

    void closeAll() {
        closed = true;
        for (Reader reader : new ArrayList<>(active)) reader.dispose(null);
    }

    /** Shared by the reader, snapshots and clipped inline surfaces. */
    abstract static class Offline extends WebViewClient {
        WebView web;
        abstract void failed();
        void receivedTitle(String title) {}

        @SuppressWarnings("deprecation")
        final void createWeb(Activity activity) {
            web = new WebView(activity);
            WebSettings settings = web.getSettings();
            settings.setBlockNetworkLoads(true);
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
                @Override public boolean onShowFileChooser(WebView view, ValueCallback<android.net.Uri[]> files,
                        FileChooserParams params) { files.onReceiveValue(null); return true; }
            });
            web.setDownloadListener((url, agent, disposition, mime, size) -> {});
            web.setOnLongClickListener(view -> true);
        }

        final void loadDocument(String document) {
            // A data URL never grants an HTTP or file origin. Rust supplies the
            // immutable sandbox and escapes the source into the opaque srcdoc.
            web.loadData(Base64.encodeToString(document.getBytes(StandardCharsets.UTF_8),
                    Base64.NO_WRAP), "text/html;charset=utf-8", "base64");
        }

        @Override public final boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
            return true;
        }
        @Override public final WebResourceResponse shouldInterceptRequest(WebView view, WebResourceRequest request) {
            String url = request.getUrl().toString();
            if (url.startsWith("data:") || url.equals("about:srcdoc") || url.equals("about:blank")) return null;
            return new WebResourceResponse("text/plain", "utf-8", new ByteArrayInputStream(new byte[0]));
        }
        @Override public final boolean onRenderProcessGone(WebView view, RenderProcessGoneDetail detail) {
            failed();
            return true;
        }
        final void destroyWeb() {
            if (web == null) return;
            if (web.getParent() instanceof ViewGroup) ((ViewGroup)web.getParent()).removeView(web);
            web.destroy();
            web = null;
        }
    }

    private final class Reader extends Offline {
        final long id;
        Dialog dialog;
        ProgressBar progress;
        boolean finished;
        final Runnable timeout = () -> dispose(null);
        Reader(long id) { this.id = id; }

        @Override void failed() { dispose(null); }
        void load(String title, String document) {
            createWeb(activity);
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

        @Override public void onPageFinished(WebView view, String url) {
            if (finished) return;
            view.postVisualStateCallback(id, new WebView.VisualStateCallback() {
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
