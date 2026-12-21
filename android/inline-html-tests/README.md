# Inline HTML WebView checks

Use a **disposable x86_64 API 35 emulator**, not a phone or a personal AVD.
The test changes its clipboard and uses the system document picker. It requires
the Android SDK/NDK, JDK and debug keystore used by `scripts/android-build.sh`,
plus OpenSSL and Python 3. The standalone wrapper uses `rustc --edition=2024`
unless `JCODE_INLINE_HTML_RENDERER` points to an executable built from
`scripts/inline_html_document.rs`.

```sh
android/inline-html-tests/build.sh                       # build the test APK only
android/inline-html-tests/build.sh --run emulator-PORT   # substitute your emulator serial
```

The script refuses physical serials and existing test installations. It uses
an ephemeral `adb reverse` mapping and per-build TLS certificate trusted only
by this test APK. No trust or permission settings are changed on the device.
The fixture server rejects unexpected request paths, cookies and referrers.

The test uses real touches, keyboard input, Chromium, clipboard writes and a
temporary owned download selected in DocumentsUI. The test activity records
browser and share intents without launching them. A test JNI receiver checks
draft text and success/failure, not the Rust chat queue. Guest fixtures use
the production Rust sandbox. `native-guard.html` deliberately substitutes a
trusted main document to test the Android checks independently of guest JS.

The suite activates Chromium's virtual Share button through accessibility
before any touch and rejects focus-only and clipped-node requests. An embedded
panel leaves Tab with the host until touched to avoid stealing editor focus.
Keyboard-only Tab and Enter in the fullscreen reader are tested separately
from keyboard activation after touching an embedded control.
