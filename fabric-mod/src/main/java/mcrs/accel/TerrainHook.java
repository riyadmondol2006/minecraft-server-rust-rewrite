package mcrs.accel;

import com.llamalad7.mixinextras.injector.wrapoperation.Operation;
import java.util.Set;
import java.util.concurrent.CompletableFuture;
import net.minecraft.core.Holder;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.WorldGenRegion;
import net.minecraft.util.Util;
import net.minecraft.world.level.StructureManager;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.biome.BiomeManager;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.chunk.ProtoChunk;
import net.minecraft.world.level.levelgen.NoiseBasedChunkGenerator;
import net.minecraft.world.level.levelgen.RandomState;
import net.minecraft.world.level.levelgen.blending.Blender;

/**
 * {@code NoiseBasedChunkGenerator.buildTerrain} wrapper. Anything the native path cannot reproduce
 * exactly goes to {@code original} (the untouched vanilla method, with every other mod's changes).
 */
public final class TerrainHook {
    private TerrainHook() {}

    /** Set while this thread runs the vanilla reference of a verification (0 = off, 1 = on, 2 = ran inline). */
    private static final ThreadLocal<int[]> INLINE = ThreadLocal.withInitial(() -> new int[1]);

    public static boolean runInline() {
        return INLINE.get()[0] == 1;
    }

    public static void markInlined() {
        INLINE.get()[0] = 2;
    }

    public static CompletableFuture<ChunkAccess> buildTerrain(NoiseBasedChunkGenerator self, ChunkAccess chunk, Blender blender, RandomState randomState,
            StructureManager structureManager, BiomeManager biomeManager, WorldGenRegion region, Set<Holder<Biome>> possibleBiomes,
            Operation<CompletableFuture<ChunkAccess>> original) {
        TerrainAccelerator acc = McrsAccel.terrainDisabled == null ? McrsAccel.accelerator(randomState) : null;
        if (acc == null || acc.generator != self) {
            return original.call(chunk, blender, randomState, structureManager, biomeManager, region, possibleBiomes);
        }
        String why;
        try {
            why = acc.precheck(chunk, blender, region);
        } catch (Throwable t) {
            why = "precheck error: " + t.getClass().getSimpleName();
        }
        if (why != null) {
            if (!why.equals("disabled")) acc.stats.fallback(why);
            return original.call(chunk, blender, randomState, structureManager, biomeManager, region, possibleBiomes);
        }
        MinecraftServer server = McrsAccel.server;
        if (McrsAccel.terrainInline && server != null && !server.isSameThread()) {
            // like C2ME's own executor for vanilla's terrain task: run on this worker
            return run(acc, chunk, blender, randomState, structureManager, biomeManager, region, possibleBiomes, original)
                    ? CompletableFuture.completedFuture(chunk)
                    : original.call(chunk, blender, randomState, structureManager, biomeManager, region, possibleBiomes);
        }
        return CompletableFuture
                .supplyAsync(() -> run(acc, chunk, blender, randomState, structureManager, biomeManager, region, possibleBiomes, original),
                        Util.backgroundExecutor().forName("buildTerrain"))
                .thenCompose(ok -> ok ? CompletableFuture.completedFuture(chunk)
                        : original.call(chunk, blender, randomState, structureManager, biomeManager, region, possibleBiomes));
    }

    /** True = the chunk got its terrain (native, or vanilla after a failed verification); false = run vanilla. */
    private static boolean run(TerrainAccelerator acc, ChunkAccess chunk, Blender blender, RandomState randomState, StructureManager structureManager,
            BiomeManager biomeManager, WorldGenRegion region, Set<Holder<Biome>> possibleBiomes, Operation<CompletableFuture<ChunkAccess>> original) {
        try {
            long t0 = System.nanoTime();
            TerrainAccelerator.Prepared p = acc.prepare(chunk, region, structureManager);
            long prepared = System.nanoTime() - t0;
            int verify = acc.takeVerification();
            if (verify != TerrainAccelerator.NO_VERIFY) {
                ProtoChunk scratch = acc.scratchCopy(chunk);
                int[] flag = INLINE.get();
                long vanilla;
                boolean inline;
                flag[0] = 1;
                try {
                    long v0 = System.nanoTime();
                    original.call(scratch, blender, randomState, structureManager, biomeManager, region, possibleBiomes).join();
                    vanilla = System.nanoTime() - v0;
                } finally {
                    inline = flag[0] == 2;
                    flag[0] = 0;
                }
                String diff = p.compare(scratch);
                if (diff != null) {
                    acc.adoptVanilla(chunk, scratch);
                    acc.stats.fallback("verification mismatch (vanilla result used)");
                    String msg = "verification against vanilla failed in chunk " + chunk.getPos() + ": " + diff;
                    if (acc.disableOnMismatch) {
                        acc.disable(msg);
                    } else {
                        McrsAccel.LOG.warn("[mcrs-accel] {} ({})", msg, acc.dimension);
                    }
                    return true;
                }
                acc.stats.verified.increment();
                if (inline) {
                    // same-thread timing of both paths; periodic samples (warm JIT) form the baseline
                    if (verify == TerrainAccelerator.VERIFY_SAMPLE) {
                        acc.stats.sampled.increment();
                        acc.stats.sampleVanillaNanos.add(vanilla);
                        acc.stats.sampleNativeNanos.add(prepared);
                    } else {
                        acc.stats.vanillaNanos.add(vanilla);
                        acc.stats.inlineVerified.increment();
                    }
                }
            }
            long c0 = System.nanoTime();
            p.commit();
            acc.stats.accelerated.increment();
            acc.stats.acceleratedNanos.add(prepared + (System.nanoTime() - c0));
            acc.stats.nativeNanos.add(p.nativeNanos);
            McrsAccel.maybeLogStats();
            return true;
        } catch (TerrainAccelerator.Unsupported u) {
            acc.stats.fallback(u.getMessage());
            return false;
        } catch (Throwable t) {
            acc.stats.fallback("error: " + t.getClass().getSimpleName());
            acc.stats.nativeErrors.increment();
            if (acc.stats.nativeErrors.sum() >= McrsAccel.config.maxNativeErrors) {
                acc.disable(McrsAccel.config.maxNativeErrors + " errors, last: " + t);
            }
            McrsAccel.LOG.warn("[mcrs-accel] accelerated terrain failed for {} in {}; using vanilla for this chunk", chunk.getPos(), acc.dimension, t);
            return false;
        }
    }
}
