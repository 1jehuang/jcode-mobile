#!/usr/bin/env bash
# Host JVM contract only. Run with bash android/tests/network-path-test.sh.
set -euo pipefail
cd "$(dirname "$0")"
export PATH="${JAVA_HOME:-$HOME/Android/jdk-21}/bin:$PATH"
out=$(mktemp -d "${JCODE_SCRATCH_DIR:-${TMPDIR:-/tmp}}/network-path.XXXXXXXX")
trap 'rm -rf "$out"' EXIT

# Compile the production observer against a controllable OS snapshot and main looper.
{
cat <<'JAVA'
import java.util.*;
public final class NetworkPathContract {
    static final class Network {}
    static final class Looper { static Looper getMainLooper() { return new Looper(); } }
    static final class Handler {
        static long now;
        static final Map<Runnable, Long> pending = new LinkedHashMap<>();
        Handler(Looper looper) {}
        boolean post(Runnable task) { return postDelayed(task, 0); }
        boolean postDelayed(Runnable task, long delay) { pending.put(task, now + delay); return true; }
        void removeCallbacks(Runnable task) { pending.remove(task); }
        static void flush() {
            while (!pending.isEmpty()) {
                Runnable next = pending.keySet().iterator().next();
                now = pending.remove(next);
                next.run();
            }
        }
    }
    static final class Context {
        final ConnectivityManager manager = new ConnectivityManager();
        Context getApplicationContext() { return this; }
        <T> T getSystemService(Class<T> type) { return type.cast(manager); }
    }
    static final class ConnectivityManager {
        abstract static class NetworkCallback {
            public abstract void onAvailable(Network network);
            public abstract void onLost(Network network);
        }
        Network active, stale;
        long freshAt;
        NetworkCallback listener;
        boolean queryFails;
        Network getActiveNetwork() {
            if (queryFails) throw new SecurityException();
            return Handler.now < freshAt ? stale : active;
        }
        void registerDefaultNetworkCallback(NetworkCallback next, Handler handler) {
            if (listener != null) throw new AssertionError("duplicate registration");
            listener = next;
        }
        void unregisterNetworkCallback(NetworkCallback old) {
            if (listener != old) throw new AssertionError("wrong registration");
            listener = null;
        }
    }
    static final List<Boolean> events = new ArrayList<>();
    static void nativeNetworkUnavailable(boolean unavailable) { events.add(unavailable); }
    static void expect(String label, Boolean... expected) {
        Handler.flush();
        if (!events.equals(Arrays.asList(expected))) {
            throw new AssertionError(label + ": expected " + Arrays.toString(expected) + ", got " + events);
        }
        events.clear();
    }
JAVA
sed -n '/^    private static final class NetworkPath {$/,/^    }$/p' \
    ../app/src/main/java/org/jcode/mobile/AndroidServices.java
cat <<'JAVA'
    public static void main(String[] args) {
        Context context = new Context();
        ConnectivityManager cm = context.manager;
        Network a = new Network(), b = new Network();
        NetworkPath path = new NetworkPath();
        path.start(context);
        path.start(context);
        expect("cold offline without an initial OS callback", true);
        ConnectivityManager.NetworkCallback first = cm.listener;
        cm.active = a;
        first.onAvailable(a);
        expect("path recovered without validation", false);

        first.onLost(a);
        cm.active = b;
        expect("replacement active before its callback");
        first.onAvailable(b);
        first.onLost(a);
        expect("late loss of previous default");
        cm.queryFails = true;
        first.onLost(b);
        expect("unknown is not offline");
        cm.queryFails = false;
        cm.active = null;
        // Android may still report the just-lost network briefly after onLost.
        cm.stale = b;
        cm.freshAt = Handler.now + 20;
        first.onLost(b);
        expect("actual loss despite stale snapshot", true);

        cm.active = a;
        first.onAvailable(a);
        expect("recovered again", false);
        first.onLost(a);
        path.stop();
        if (cm.listener != null || !Handler.pending.isEmpty()) throw new AssertionError("pending after pause");
        path.start(context);
        expect("foreground snapshot", false);
        cm.active = null;
        first.onLost(a);
        expect("stale callback after resume");
        cm.listener.onLost(a);
        expect("new callback after resume", true);
        path.stop();
        path.stop();
        first.onAvailable(b);
        expect("no updates after destroy");
        System.out.println("PASS: Android network path lifecycle");
    }
}
JAVA
} > "$out/NetworkPathContract.java"
javac --release 8 -Xlint:-options -d "$out" "$out/NetworkPathContract.java"
java -cp "$out" NetworkPathContract
