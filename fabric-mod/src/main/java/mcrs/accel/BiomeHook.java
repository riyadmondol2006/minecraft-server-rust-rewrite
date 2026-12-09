package mcrs.accel;

import com.llamalad7.mixinextras.injector.wrapoperation.Operation;
import java.util.concurrent.CompletableFuture;
import net.minecraft.core.Holder;
import net.minecraft.core.QuartPos;
import net.minecraft.server.MinecraftServer;
import net.minecraft.util.Util;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.StructureManager;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.biome.BiomeResolver;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.chunk.ChunkGenerator;
import net.minecraft.world.level.chunk.ProtoChunk;
import net.minecraft.world.level.levelgen.RandomState;
import net.minecraft.world.level.levelgen.blending.Blender;
import net.minecraft.world.level.levelgen.densityfunction.DensityBufferPool;
import net.minecraft.world.level.levelgen.densityfunction.SamplerContext;

/**
 * {@code ChunkGenerator.createBiomes} wrapper (the {@code biomes} chunk status): vanilla
 * {@code doCreateBiomes} computed natively (climate volume sampling + biome R-tree) and stored
 * through vanilla's own {@code fillBiomesFromNoise}. Lookups that are exact R-tree ties between
 * different biomes (vanilla resolves them with a per-thread "last result") send the chunk to
 * {@code original}, like every chunk the native path does not cover.
 */
public final class BiomeHook {
    private BiomeHook() {}

    public static CompletableFuture<ChunkAccess> createBiomes(ChunkGenerator self, RandomState randomState, Blender blender, StructureManager structureManager,
            ChunkAccess chunk, Operation<CompletableFuture<ChunkAccess>> original) {
        TerrainAccelerator acc = McrsAccel.biomesDisabled == null ? McrsAccel.accelerator(randomState) : null;
        if (acc == null || acc.generator != self || !acc.biomesActive()) {
            return original.call(randomState, blender, structureManager, chunk);
        }
        String why;
        try {
            why = acc.biomePrecheck(chunk, blender);
        } catch (Throwable t) {
            why = "precheck error: " + t.getClass().getSimpleName();
        }
        if (why != null) {
            acc.biomeStats.fallback(why);
            return original.call(randomState, blender, structureManager, chunk);
        }
        MinecraftServer server = McrsAccel.server;
        if (McrsAccel.terrainInline && server != null && !server.isSameThread()) {
            return run(acc, randomState, chunk) ? CompletableFuture.completedFuture(chunk) : original.call(randomState, blender, structureManager, chunk);
        }
        // vanilla runs doCreateBiomes on the background executor too
        return CompletableFuture.supplyAsync(() -> run(acc, randomState, chunk), Util.backgroundExecutor().forName("createBiomes"))
                .thenCompose(ok -> ok ? CompletableFuture.completedFuture(chunk) : original.call(randomState, blender, structureManager, chunk));
    }

    /** True = the chunk got its biomes (native, or vanilla after a failed verification); false = run vanilla. */
    private static boolean run(TerrainAccelerator acc, RandomState randomState, ChunkAccess chunk) {
        Stats st = acc.biomeStats;
        try {
            long t0 = System.nanoTime();
            ChunkPos pos = chunk.getPos();
            int[] ids;
            try {
                ids = NativeBridge.buildBiomes(acc.handle, pos.x(), pos.z());
            } catch (RuntimeException e) {
                st.nativeErrors.increment();
                if (st.nativeErrors.sum() >= McrsAccel.config.maxNativeErrors) acc.disableBiomes(McrsAccel.config.maxNativeErrors + " native errors, last: " + e.getMessage());
                McrsAccel.LOG.warn("[mcrs-accel] native biomes failed for {} {} ({}); using vanilla for this chunk", acc.dimension, pos, e.getMessage());
                st.fallback("native error");
                return false;
            }
            if (ids == null) {
                st.fallback("biome R-tree tie (decided by vanilla's per-thread last result)");
                return false;
            }
            long nativeNanos = System.nanoTime() - t0;
            if (ids.length != acc.quarts) throw new IllegalStateException("native biome count " + ids.length);
            Holder<Biome>[] holders = acc.biomeHolders;
            @SuppressWarnings("unchecked")
            Holder<Biome>[] mapped = new Holder[ids.length];
            for (int i = 0; i < ids.length; i++) {
                int b = ids[i];
                if (b < 0 || b >= holders.length || holders[b] == null) throw new IllegalStateException("native biome index " + b);
                mapped[i] = holders[b];
            }
            int qx0 = QuartPos.fromBlock(pos.getMinBlockX()), qy0 = QuartPos.fromBlock(chunk.getMinY()), qz0 = QuartPos.fromBlock(pos.getMinBlockZ());
            BiomeResolver nativeResolver = (qx, qy, qz) -> mapped[((qy - qy0) * 4 + (qz - qz0)) * 4 + (qx - qx0)];
            int verify = acc.takeBiomeVerification();
            if (verify != TerrainAccelerator.NO_VERIFY) {
                String diff = compareWithVanilla(acc, randomState, chunk, nativeResolver, qx0, qy0, qz0);
                if (diff != null) {
                    st.fallback("verification mismatch (vanilla result used)");
                    String msg = "biome verification against vanilla failed in chunk " + pos + ": " + diff;
                    if (acc.disableOnMismatch) acc.disableBiomes(msg);
                    else McrsAccel.LOG.warn("[mcrs-accel] {} ({})", msg, acc.dimension);
                    return false;
                }
                st.verified.increment();
            }
            // vanilla's own section fill (palette order, container recreation) with the native values
            chunk.fillBiomesFromNoise(nativeResolver);
            st.accelerated.increment();
            st.nativeNanos.add(nativeNanos);
            st.acceleratedNanos.add(System.nanoTime() - t0);
            return true;
        } catch (Throwable t) {
            st.fallback("error: " + t.getClass().getSimpleName());
            st.nativeErrors.increment();
            if (st.nativeErrors.sum() >= McrsAccel.config.maxNativeErrors) acc.disableBiomes(McrsAccel.config.maxNativeErrors + " errors, last: " + t);
            McrsAccel.LOG.warn("[mcrs-accel] accelerated biomes failed for {} in {}; using vanilla for this chunk", chunk.getPos(), acc.dimension, t);
            return false;
        }
    }

    /**
     * vanilla {@code doCreateBiomes} on a scratch copy (vanilla's own fill loop, so its R-tree
     * lookups run in vanilla's order) vs the native values, quart by quart; null = identical.
     */
    private static String compareWithVanilla(TerrainAccelerator acc, RandomState randomState, ChunkAccess chunk, BiomeResolver nativeResolver, int qx0, int qy0, int qz0) {
        ProtoChunk scratch = acc.scratchCopy(chunk);
        DensityBufferPool pool = randomState.acquireDensityBufferPool();
        try {
            var sampler = randomState.createClimateSampler(SamplerContext.builder().enableCaches().useBufferArena(pool).build());
            int qh = QuartPos.fromBlock(chunk.getHeight());
            scratch.fillBiomesFromNoise(acc.generator.getBiomeSource().createResolverForChunk(sampler, qx0, qy0, qz0, QuartPos.fromBlock(16), qh, QuartPos.fromBlock(16)));
            for (int qy = qy0; qy < qy0 + qh; qy++) {
                for (int qz = qz0; qz < qz0 + 4; qz++) {
                    for (int qx = qx0; qx < qx0 + 4; qx++) {
                        Holder<Biome> v = scratch.getSections()[(qy - qy0) >> 2].getNoiseBiome(qx & 3, qy & 3, qz & 3);
                        Holder<Biome> n = nativeResolver.getNoiseBiome(qx, qy, qz);
                        if (v != n) {
                            return "quart " + qx + "," + qy + "," + qz + ": native " + n.unwrapKey().map(k -> k.identifier().toString()).orElse("?")
                                    + ", vanilla " + v.unwrapKey().map(k -> k.identifier().toString()).orElse("?");
                        }
                    }
                }
            }
            return null;
        } finally {
            randomState.releaseDensityBufferPool(pool);
        }
    }
}
