package mcrs.accel.light;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.concurrent.CopyOnWriteArrayList;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.ThreadedLevelLightEngine;
import net.minecraft.world.level.chunk.LightChunkGetter;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/**
 * Lighting acceleration (opt-in, {@code "light": true}): one {@link LightBridge} per dimension,
 * created by the {@code ThreadedLevelLightEngine} constructor hook once {@link #configure} allowed
 * it at server start; disabled for the rest of the run on the first native error (vanilla
 * lighting continues). Independent of terrain acceleration.
 */
public final class LightAccel {
    public static final Logger LOG = LoggerFactory.getLogger("mcrs-accel");
    public static final Timing timing = new Timing();

    /** Why lighting is not accelerated (null = on). */
    private static volatile String disabled = "not initialized";
    /** Chunk writes are logged for the native block mirror (true while a bridge is active). */
    public static volatile boolean recording;
    private static final List<LightBridge> BRIDGES = new CopyOnWriteArrayList<>();

    private LightAccel() {}

    /** Server start: {@code reason} = why lighting must stay vanilla, or null to accelerate it. */
    public static void configure(String reason) {
        if (reason == null) {
            String missing = LightMixinPlugin.missingHooks();
            if (missing != null) reason = "hooks not applied (mixin conflict): " + missing;
        }
        disabled = reason;
        if (reason == null) {
            LOG.info("[mcrs-accel] lighting acceleration active: block and sky light propagation runs natively");
        } else {
            LOG.info("[mcrs-accel] lighting acceleration off: {}", reason);
        }
    }

    public static boolean active() {
        return disabled == null;
    }

    public static String disabledReason() {
        return disabled;
    }

    /** First native problem: stop accelerating lighting everywhere (vanilla takes over the same batch). */
    static synchronized void fail(String reason) {
        if (disabled == null) {
            disabled = reason;
            recording = false;
            LOG.error("[mcrs-accel] lighting acceleration disabled: {} (vanilla lighting is used from now on)", reason);
        }
    }

    /** Called by the {@code ThreadedLevelLightEngine} constructor. */
    public static void attach(ThreadedLevelLightEngine engine, LightChunkGetter chunks) {
        if (!active()) return;
        String dim = chunks.getLevel() instanceof ServerLevel level ? level.dimension().identifier().toString() : "unknown";
        try {
            LightBridge bridge = new LightBridge(engine, chunks, dim);
            ((BridgeHolder) engine).mcrs$setBridge(bridge);
            BRIDGES.add(bridge);
            recording = true;
        } catch (Throwable t) {
            fail(dim + ": could not create the native light engine (" + t + ")");
        }
    }

    /** Called by the {@code LevelLightEngine.runLightUpdates} hook. */
    public static Integer runNative(LightBridge bridge) {
        return bridge.run();
    }

    /** Server stopped: free the native engines. */
    public static void stopped() {
        recording = false;
        for (LightBridge b : BRIDGES) {
            try {
                b.close();
            } catch (RuntimeException e) {
                LOG.warn("[mcrs-accel] closing the light engine of {}: {}", b.dimension, e.toString());
            }
        }
        BRIDGES.clear();
    }

    /** Lines for {@code /mcrs-accel} and the periodic / final summary. */
    public static List<String> status() {
        List<String> out = new ArrayList<>();
        out.add("lighting: " + (active() ? "on" : "off (" + disabled + ")") + "; " + timing.summary());
        for (LightBridge b : BRIDGES) {
            LightBridge.Stats s = b.stats;
            long[] n = b.nativeStats();
            out.add(String.format(Locale.ROOT,
                    "  %s lighting: %d batches (%d native) in %.1f ms (Java sync %.1f, native %.1f = propagate %.1f + records %.1f); %d queue entries; %d chunks mirrored, %d snapshots, %d block updates, %d layers written",
                    b.dimension, s.batches, s.nativeBatches, s.nanos / 1e6, s.syncNanos / 1e6, s.nativeNanos / 1e6, n[4] / 1e6, (n[3] + n[5]) / 1e6, n[6],
                    b.mirroredChunks(), s.fullSnapshots, s.blockUpdates, s.layersWritten));
        }
        return out;
    }
}
