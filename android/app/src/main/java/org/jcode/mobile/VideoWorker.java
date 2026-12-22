package org.jcode.mobile;

import java.util.concurrent.Callable;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.FutureTask;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.TimeoutException;
import java.util.concurrent.atomic.AtomicBoolean;

/** One slot per operation, no backlog. A native codec may outlive interruption.
 * Only its worker releases the slot. A late result has no route to the app. */
final class VideoWorker {
    private final String name;
    private final AtomicBoolean busy = new AtomicBoolean();

    VideoWorker(String name) { this.name = name; }

    byte[] run(Callable<byte[]> render, long timeoutMs, int limit) {
        if (Thread.currentThread().isInterrupted() || !busy.compareAndSet(false, true)) return null;
        long deadline = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(timeoutMs);
        FutureTask<byte[]> result;
        Thread worker;
        try {
            result = new FutureTask<>(() -> {
                try { return render.call(); }
                finally { busy.set(false); }
            });
            worker = new Thread(result, name);
            worker.setDaemon(true);
            worker.start();
        } catch (RuntimeException | OutOfMemoryError unavailable) {
            busy.set(false);
            return null;
        }
        try {
            byte[] bytes = result.get(deadline - System.nanoTime(), TimeUnit.NANOSECONDS);
            if (deadline - System.nanoTime() <= 0 || Thread.currentThread().isInterrupted()) return null;
            return bytes != null && bytes.length > 0 && bytes.length <= limit ? bytes : null;
        } catch (InterruptedException canceled) { Thread.currentThread().interrupt(); }
        catch (ExecutionException failed) { return null; }
        catch (TimeoutException expired) { /* Don't wait for codec teardown. */ }
        worker.interrupt();
        return null;
    }
}
