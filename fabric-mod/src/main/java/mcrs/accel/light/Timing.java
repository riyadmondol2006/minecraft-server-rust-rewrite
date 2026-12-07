package mcrs.accel.light;

import java.util.concurrent.atomic.LongAdder;

/** Light-thread time, measured the same way with acceleration on and off (all dimensions). */
public final class Timing {
    /** Whole light batches ({@code ThreadedLevelLightEngine.runUpdate}: tasks + propagation). */
    final LongAdder batchNanos = new LongAdder();
    final LongAdder batches = new LongAdder();
    /** {@code runLightUpdates} on the vanilla path. */
    final LongAdder vanillaNanos = new LongAdder();
    final LongAdder vanillaRuns = new LongAdder();
    /** {@code runLightUpdates} replaced by the native path. */
    final LongAdder nativeNanos = new LongAdder();
    final LongAdder nativeRuns = new LongAdder();

    public void batch(long nanos) {
        batchNanos.add(nanos);
        batches.increment();
    }

    public void propagation(long nanos, boolean accelerated) {
        (accelerated ? nativeNanos : vanillaNanos).add(nanos);
        (accelerated ? nativeRuns : vanillaRuns).increment();
    }

    public long nativeRuns() {
        return nativeRuns.sum();
    }

    String summary() {
        return String.format(java.util.Locale.ROOT, "light batches %d in %.1f ms; runLightUpdates: vanilla %d in %.1f ms, native %d in %.1f ms",
                batches.sum(), batchNanos.sum() / 1e6, vanillaRuns.sum(), vanillaNanos.sum() / 1e6, nativeRuns.sum(), nativeNanos.sum() / 1e6);
    }
}
