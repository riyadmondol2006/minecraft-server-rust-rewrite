package mcrs.accel;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicLong;
import mcrs.accel.light.LightAccel;
import mcrs.accel.light.PacketAudit;
import net.fabricmc.api.ModInitializer;
import net.fabricmc.fabric.api.command.v2.CommandRegistrationCallback;
import net.fabricmc.fabric.api.event.lifecycle.v1.ServerLevelEvents;
import net.fabricmc.fabric.api.event.lifecycle.v1.ServerLifecycleEvents;
import net.fabricmc.loader.api.FabricLoader;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.world.level.chunk.ChunkGenerator;
import net.minecraft.world.level.levelgen.NoiseBasedChunkGenerator;
import net.minecraft.world.level.levelgen.RandomState;
import org.slf4j.Logger;
import org.slf4j.LoggerFactory;

/** Entry point: loads the config and the native library, sets up one accelerator per level. */
public final class McrsAccel implements ModInitializer {
    public static final Logger LOG = LoggerFactory.getLogger("mcrs-accel");

    static AccelConfig config = new AccelConfig();
    /** Why nothing is accelerated at all (null = may run). */
    static volatile String globalDisabled = "not initialized";
    /** Why terrain is not accelerated on this server (null = may run). */
    static volatile String terrainDisabled;
    /** Why the biomes step is not accelerated on this server (null = may run). */
    static volatile String biomesDisabled;
    /** Why the features step is not accelerated on this server (null = may run). */
    static volatile String featuresDisabled;
    /** Run native terrain on the requesting thread (see {@link AccelConfig#terrainExecutor}). */
    static volatile boolean terrainInline;
    static volatile MinecraftServer server;
    private static final Map<RandomState, TerrainAccelerator> ACCELERATORS = new ConcurrentHashMap<>();
    private static final Map<String, String> LEVEL_STATUS = new ConcurrentHashMap<>();
    private static volatile BlockStateTable states;
    private static volatile byte[] sharedBlob;
    private static final AtomicLong nextStatsLog = new AtomicLong();

    @Override
    public void onInitialize() {
        PacketAudit.initialize();
        ServerLifecycleEvents.SERVER_STARTING.register(McrsAccel::serverStarting);
        ServerLifecycleEvents.SERVER_STOPPING.register(PacketAudit::dump);
        ServerLevelEvents.LOAD.register(McrsAccel::levelLoad);
        ServerLevelEvents.UNLOAD.register((server, level) -> levelUnload(level));
        ServerLifecycleEvents.END_DATA_PACK_RELOAD.register((server, resources, success) -> {
            if (success) rebuildAll(server);
        });
        ServerLifecycleEvents.SERVER_STOPPED.register(server -> {
            logSummary();
            LightAccel.stopped();
            for (TerrainAccelerator a : ACCELERATORS.values()) a.free();
            ACCELERATORS.clear();
            LEVEL_STATUS.clear();
            sharedBlob = null;
        });
        CommandRegistrationCallback.EVENT.register((dispatcher, registryAccess, environment) -> AccelCommand.register(dispatcher));
    }

    /** Config and native library, (re)checked at every server start; nothing happens on a pure client. */
    private static void loadConfigAndNative() {
        config = AccelConfig.load(FabricLoader.getInstance().getConfigDir().resolve("mcrs-accel.json"));
        if (!config.enabled) {
            globalDisabled = "disabled in config/mcrs-accel.json";
        } else if (NativeBridge.isLoaded() || NativeBridge.load(FabricLoader.getInstance().getGameDir().resolve(".mcrs-accel").resolve("natives"))) {
            if (globalDisabled != null) LOG.info("[mcrs-accel] loaded {}", NativeBridge.version());
            globalDisabled = null;
        } else {
            globalDisabled = "native library unavailable: " + NativeBridge.loadError();
        }
        if (globalDisabled != null) {
            LOG.warn("[mcrs-accel] acceleration disabled: {} (vanilla generation is used)", globalDisabled);
        }
    }

    private static void serverStarting(MinecraftServer server) {
        sharedBlob = null;
        terrainDisabled = null;
        biomesDisabled = null;
        featuresDisabled = null;
        loadConfigAndNative();
        String lightReason = globalDisabled != null ? globalDisabled
                : !config.light ? "not enabled (opt in with \"light\": true in config/mcrs-accel.json)"
                : Compat.lightBlocker(config);
        LightAccel.configure(lightReason);
        if (globalDisabled != null) return;
        String blocker = Compat.terrainBlocker(config);
        if (!config.terrain) {
            terrainDisabled = "terrain disabled in config/mcrs-accel.json";
        } else if (!McrsHooked.class.isAssignableFrom(NoiseBasedChunkGenerator.class)) {
            terrainDisabled = "the buildTerrain hook was not applied (mixin conflict)";
        } else {
            terrainDisabled = blocker;
        }
        if (!config.biomes) {
            biomesDisabled = "biomes disabled in config/mcrs-accel.json";
        } else if (!McrsBiomesHooked.class.isAssignableFrom(ChunkGenerator.class)) {
            biomesDisabled = "the createBiomes hook was not applied (mixin conflict)";
        } else {
            biomesDisabled = blocker != null ? blocker : Compat.biomeBlocker(config);
        }
        if (!config.features) {
            featuresDisabled = "not enabled (opt in with \"features\": true in config/mcrs-accel.json)";
        } else if (!McrsBiomesHooked.class.isAssignableFrom(ChunkGenerator.class)) {
            featuresDisabled = "the applyBiomeDecoration hook was not applied (mixin conflict)";
        } else {
            featuresDisabled = blocker != null ? blocker : Compat.featureBlocker(config);
        }
        if (terrainDisabled != null) {
            LOG.warn("[mcrs-accel] terrain acceleration disabled: {}", terrainDisabled);
        }
        if (featuresDisabled != null && config.features) {
            LOG.warn("[mcrs-accel] feature acceleration disabled: {}", featuresDisabled);
        }
        if (biomesDisabled != null) {
            LOG.warn("[mcrs-accel] biome acceleration disabled: {}", biomesDisabled);
        }
        McrsAccel.server = server;
        terrainInline = switch (config.terrainExecutor) {
            case "inline" -> true;
            case "async" -> false;
            // C2ME's chunk system runs vanilla's terrain task inline (executor Runnable::run)
            default -> FabricLoader.getInstance().isModLoaded("c2me-rewrites-chunk-system");
        };
        if ((terrainDisabled == null || biomesDisabled == null || featuresDisabled == null) && terrainInline) {
            LOG.info("[mcrs-accel] native terrain runs on the requesting chunk worker thread (terrainExecutor={})", config.terrainExecutor);
        }
    }

    private static synchronized void levelLoad(MinecraftServer server, ServerLevel level) {
        String dim = level.dimension().identifier().toString();
        if (globalDisabled != null || (terrainDisabled != null && biomesDisabled != null && featuresDisabled != null)) {
            LEVEL_STATUS.put(dim, "off: " + (globalDisabled != null ? globalDisabled : terrainDisabled));
            return;
        }
        long t0 = System.nanoTime();
        try {
            if (states == null) {
                states = BlockStateTable.build(NativeBridge.blockStateKeys());
                if (states.missing() > 0) {
                    LOG.info("[mcrs-accel] {} of {} vanilla block states are absent on this server; chunks needing them use vanilla", states.missing(), states.size());
                }
            }
            if (sharedBlob == null) {
                RegistryExport e = RegistryExport.of(server.registryAccess(), featuresDisabled == null ? server : null);
                sharedBlob = e.blob();
                if (!e.failures.isEmpty()) {
                    LOG.info("[mcrs-accel] {} registry entries could not be encoded (only a problem if a dimension uses them): {}", e.failures.size(),
                            e.failures.size() > 5 ? e.failures.subList(0, 5) + " ..." : e.failures);
                }
            }
            TerrainAccelerator acc = TerrainAccelerator.create(level, sharedBlob, states, config, featuresDisabled == null);
            TerrainAccelerator old = ACCELERATORS.put(acc.randomState, acc);
            if (old != null) old.free();
            LEVEL_STATUS.put(dim, "on");
            LOG.info("[mcrs-accel] native generator for {} ready in {} ms, self-check passed (terrain {}, biomes {}, features {})", dim,
                    (System.nanoTime() - t0) / 1_000_000, terrainDisabled == null ? "on" : "off", biomesDisabled == null ? "on" : "off",
                    featuresDisabled != null ? "off" : acc.featuresActive() ? "on" : "off: " + acc.featuresDisabledReason());
        } catch (TerrainAccelerator.Unsupported e) {
            LEVEL_STATUS.put(dim, "off: " + e.getMessage());
            LOG.info("[mcrs-accel] terrain acceleration not used for {}: {}", dim, e.getMessage());
        } catch (Throwable t) {
            LEVEL_STATUS.put(dim, "off: setup error " + t);
            LOG.warn("[mcrs-accel] terrain acceleration not used for {}: setup failed", dim, t);
        }
    }

    private static synchronized void levelUnload(ServerLevel level) {
        ACCELERATORS.values().removeIf(a -> {
            if (a.level != level) return false;
            a.free();
            return true;
        });
    }

    private static synchronized void rebuildAll(MinecraftServer server) {
        if (ACCELERATORS.isEmpty()) return;
        LOG.info("[mcrs-accel] data packs reloaded: rebuilding native generators");
        sharedBlob = null;
        List<ServerLevel> levels = new ArrayList<>();
        server.getAllLevels().forEach(levels::add);
        for (ServerLevel l : levels) {
            levelUnload(l);
            levelLoad(server, l);
        }
    }

    /** The block-state table shared by all levels (null before the first level loads). */
    static BlockStateTable states() {
        return states;
    }

    /** The accelerator of the level owning {@code randomState}, or null. */
    static TerrainAccelerator accelerator(RandomState randomState) {
        return ACCELERATORS.get(randomState);
    }

    static Map<String, String> levelStatus() {
        return LEVEL_STATUS;
    }

    static List<TerrainAccelerator> accelerators() {
        return new ArrayList<>(ACCELERATORS.values());
    }

    /** Called from generation threads; logs a summary at most every {@code statsLogMinutes}. */
    static void maybeLogStats() {
        if (config.statsLogMinutes <= 0) return;
        long now = System.nanoTime();
        long next = nextStatsLog.get();
        if (next == 0) {
            nextStatsLog.compareAndSet(0, now + config.statsLogMinutes * 60_000_000_000L);
            return;
        }
        if (now >= next && nextStatsLog.compareAndSet(next, now + config.statsLogMinutes * 60_000_000_000L)) {
            logSummary();
        }
    }

    static void logSummary() {
        for (TerrainAccelerator a : accelerators()) {
            for (String line : AccelCommand.describe(a)) LOG.info("[mcrs-accel] {}", line);
        }
        if (LightAccel.active() || LightAccel.timing.nativeRuns() > 0) {
            for (String line : LightAccel.status()) LOG.info("[mcrs-accel] {}", line);
        }
    }
}
