package org.jcode.mobile;

import android.app.NativeActivity;
import android.content.Intent;
import android.os.Bundle;
import java.util.concurrent.ConcurrentLinkedQueue;

/** Record external intents without opening a browser or sharing test text. */
public final class InlineHtmlTestActivity extends NativeActivity {
    static { System.loadLibrary("inline_fixture"); }
    static volatile String draft;
    static volatile boolean acceptDraft = true;
    static boolean recordDraft(String text) { draft = text; return acceptDraft; }

    final ConcurrentLinkedQueue<Intent> external = new ConcurrentLinkedQueue<>();
    final InlineHtmlPicker picker = new InlineHtmlPicker(this);
    InlineHtmlSurfaces cards;
    InlineHtml reader;
    volatile Intent picking;
    volatile int pickerCode;

    @Override public void startActivityForResult(Intent intent, int code, Bundle options) {
        if (Intent.ACTION_OPEN_DOCUMENT.equals(intent.getAction())) {
            pickerCode = code;
            picking = intent;
            super.startActivityForResult(intent, code, options);
        } else external.add(intent);
    }

    @Override protected void onActivityResult(int request, int result, Intent data) {
        picking = null;
        if (!picker.result(request, result, data)) super.onActivityResult(request, result, data);
    }

    @Override protected void onPause() {
        if (cards != null) cards.setPaused(true);
        if (reader != null) reader.setPaused(true);
        super.onPause();
    }

    @Override protected void onResume() {
        super.onResume();
        if (cards != null) cards.setPaused(false);
        if (reader != null) reader.setPaused(false);
    }
}
