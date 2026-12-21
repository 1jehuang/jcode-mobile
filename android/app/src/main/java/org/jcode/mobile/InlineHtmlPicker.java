package org.jcode.mobile;

import android.app.Activity;
import android.content.ClipData;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.pm.ProviderInfo;
import android.net.Uri;
import android.os.Process;
import android.webkit.MimeTypeMap;
import android.webkit.ValueCallback;
import android.webkit.WebChromeClient.FileChooserParams;
import android.webkit.WebView;
import java.util.ArrayList;
import java.util.Locale;
import java.util.regex.Pattern;

/** Activity-thread, shared by cards and the reader. No camera or persistent grants. */
final class InlineHtmlPicker {
    private static final Pattern MIME = Pattern.compile("[a-z0-9.+_-]+/([a-z0-9.+_-]+|\\*)");
    private static int next;
    private final Activity activity;
    private WebView owner;
    private ValueCallback<Uri[]> callback;
    private boolean multiple;
    private int request;

    InlineHtmlPicker(Activity activity) { this.activity = activity; }

    void show(WebView view, ValueCallback<Uri[]> files, FileChooserParams params) {
        if (owner != null || (params.getMode() != FileChooserParams.MODE_OPEN
                && params.getMode() != FileChooserParams.MODE_OPEN_MULTIPLE)) {
            files.onReceiveValue(null);
            return;
        }
        owner = view;
        callback = files;
        multiple = params.getMode() == FileChooserParams.MODE_OPEN_MULTIPLE;
        // Distinct from AndroidServices' media (0x4000..0x7fff) and permission requests.
        request = 0x8000 | (++next & 0x3fff);
        try {
            ArrayList<String> types = new ArrayList<>();
            String[] accept = params.getAcceptTypes();
            for (int i = 0; i < Math.min(32, accept.length); i++) {
                if (accept[i] == null || accept[i].length() > 127) continue;
                String type = accept[i].trim().toLowerCase(Locale.ROOT);
                if (type.startsWith(".")) type = MimeTypeMap.getSingleton().getMimeTypeFromExtension(type.substring(1));
                if (type != null && MIME.matcher(type).matches()) types.add(type);
            }
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE)
                    .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, multiple)
                    .setType(types.size() == 1 ? types.get(0) : "*/*");
            if (types.size() > 1) intent.putExtra(Intent.EXTRA_MIME_TYPES, types.toArray(new String[0]));
            activity.startActivityForResult(intent, request);
        } catch (RuntimeException unavailable) { finish(null); }
    }

    boolean result(int code, int status, Intent data) {
        if (owner == null || code != request) return false;
        Uri[] selection = null;
        if (status == Activity.RESULT_OK && data != null) {
            try { selection = selected(data); }
            catch (RuntimeException ignored) { /* Malformed or revoked result. */ }
        }
        finish(selection);
        return true;
    }

    private Uri[] selected(Intent data) {
        ClipData clip = data.getClipData();
        int count = clip == null ? 1 : clip.getItemCount();
        if (count < 1 || count > (multiple ? 64 : 1)) return null;
        Uri[] uris = new Uri[count];
        for (int i = 0; i < count; i++) {
            Uri uri = clip == null ? data.getData() : clip.getItemAt(i).getUri();
            if (uri == null || !"content".equals(uri.getScheme()) || uri.getAuthority() == null
                    || uri.getUserInfo() != null) return null;
            // WebView reads with our UID. Never grant it private app providers,
            // file paths or a URI the picker didn't explicitly grant us.
            ProviderInfo provider = activity.getPackageManager().resolveContentProvider(uri.getAuthority(), 0);
            if (provider == null || provider.applicationInfo.uid == Process.myUid()
                    || activity.checkUriPermission(uri, Process.myPid(), Process.myUid(),
                            Intent.FLAG_GRANT_READ_URI_PERMISSION) != PackageManager.PERMISSION_GRANTED) return null;
            uris[i] = uri;
        }
        return uris;
    }

    void cancel(WebView view) {
        if (owner != view) return;
        int code = request;
        finish(null);
        try { activity.finishActivity(code); }
        catch (RuntimeException ignored) { /* Late results are fenced by the request code. */ }
    }

    private void finish(Uri[] selection) {
        ValueCallback<Uri[]> files = callback;
        owner = null;
        callback = null;
        files.onReceiveValue(selection);
    }
}
