package mcrs.accel;

import java.util.Map;
import java.util.TreeMap;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.LongAdder;

/** Counters of one dimension's terrain acceleration (thread-safe, lock-free). */
public final class Stats {
    public final LongAdder accelerated = new LongAdder();
    /** Nanoseconds of the whole accelerated path (inputs, native call, decode, write-back). */
    public final LongAdder acceleratedNanos = new LongAdder();
    /** Nanoseconds inside the native call only. */
    public final LongAdder nativeNanos = new LongAdder();
    public final LongAdder verified = new LongAdder();
    /** Verified chunks whose vanilla reference ran on the same thread (timing comparable). */
    public final LongAdder inlineVerified = new LongAdder();
    /** Vanilla terrain time of those chunks (the first ones of a dimension: cold JIT). */
    public final LongAdder vanillaNanos = new LongAdder();
    /** Periodic samples (warm JIT): vanilla and native time of the same chunks on the same thread. */
    public final LongAdder sampled = new LongAdder();
    public final LongAdder sampleVanillaNanos = new LongAdder();
    public final LongAdder sampleNativeNanos = new LongAdder();
    public final LongAdder nativeErrors = new LongAdder();
    /** Native chunks whose Beardifier had structure pieces or junctions (terrain adaptation exercised). */
    public final LongAdder beardified = new LongAdder();
    private final Map<String, LongAdder> fallbacks = new ConcurrentHashMap<>();

    public void fallback(String reason) {
        fallbacks.computeIfAbsent(reason, r -> new LongAdder()).increment();
    }

    public Map<String, Long> fallbacks() {
        Map<String, Long> m = new TreeMap<>();
        fallbacks.forEach((k, v) -> m.put(k, v.sum()));
        return m;
    }

    public long fallbackTotal() {
        long n = 0;
        for (LongAdder a : fallbacks.values()) n += a.sum();
        return n;
    }

    public double avgAcceleratedMs() {
        long n = accelerated.sum();
        return n == 0 ? Double.NaN : acceleratedNanos.sum() / 1e6 / n;
    }

    /** Vanilla ms/chunk on the same thread from the periodic (warm JIT) samples, NaN with fewer than 4. */
    public double avgVanillaMs() {
        long n = sampled.sum();
        return n >= 4 ? sampleVanillaNanos.sum() / 1e6 / n : Double.NaN;
    }

    /** Native ms/chunk of the same sampled chunks, NaN with fewer than 4. */
    public double avgNativeSampleMs() {
        long n = sampled.sum();
        return n >= 4 ? sampleNativeNanos.sum() / 1e6 / n : Double.NaN;
    }

    /** Vanilla ms/chunk of the first verified chunks of the dimension (cold JIT: not a baseline). */
    public double avgColdVanillaMs() {
        long m = inlineVerified.sum();
        return m == 0 ? Double.NaN : vanillaNanos.sum() / 1e6 / m;
    }

    /** Estimated thread time saved (NaN until there are 4 periodic samples). */
    public double estimatedSavedSeconds() {
        double v = avgVanillaMs(), a = avgNativeSampleMs();
        if (Double.isNaN(v) || Double.isNaN(a)) return Double.NaN;
        return accelerated.sum() * (v - a) / 1000.0;
    }
}
