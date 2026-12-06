package mcrs.accel.mixin;

import com.llamalad7.mixinextras.injector.wrapmethod.WrapMethod;
import com.llamalad7.mixinextras.injector.wrapoperation.Operation;
import com.llamalad7.mixinextras.injector.wrapoperation.WrapOperation;
import java.util.Set;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.Executor;
import java.util.function.Supplier;
import mcrs.accel.McrsHooked;
import mcrs.accel.TerrainHook;
import net.minecraft.core.Holder;
import net.minecraft.server.level.WorldGenRegion;
import net.minecraft.world.level.StructureManager;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.biome.BiomeManager;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.levelgen.NoiseBasedChunkGenerator;
import net.minecraft.world.level.levelgen.RandomState;
import net.minecraft.world.level.levelgen.blending.Blender;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;

/**
 * Wraps (never replaces) {@code buildTerrain}: other mods' changes to the method stay in
 * {@code original}, which runs whenever the native path does not apply.
 */
@Mixin(NoiseBasedChunkGenerator.class)
abstract class NoiseBasedChunkGeneratorMixin implements McrsHooked {
    @WrapMethod(method = "buildTerrain")
    private CompletableFuture<ChunkAccess> mcrs_accel$buildTerrain(ChunkAccess chunk, Blender blender, RandomState randomState,
            StructureManager structureManager, BiomeManager biomeManager, WorldGenRegion carverBiomeRegion, Set<Holder<Biome>> possibleBiomes,
            Operation<CompletableFuture<ChunkAccess>> original) {
        return TerrainHook.buildTerrain((NoiseBasedChunkGenerator) (Object) this, chunk, blender, randomState, structureManager, biomeManager,
                carverBiomeRegion, possibleBiomes, original);
    }

    /**
     * Only while the mod verifies a chunk against vanilla: run vanilla's terrain task on the calling
     * thread (so both paths are timed on the same thread). Optional: if another mod redirects this
     * call the injector is skipped and verification simply waits for the queued task.
     */
    @SuppressWarnings({"rawtypes", "unchecked"})
    @WrapOperation(method = "buildTerrain", at = @At(value = "INVOKE",
            target = "Ljava/util/concurrent/CompletableFuture;supplyAsync(Ljava/util/function/Supplier;Ljava/util/concurrent/Executor;)Ljava/util/concurrent/CompletableFuture;"))
    private CompletableFuture mcrs_accel$inlineForVerification(Supplier supplier, Executor executor, Operation<CompletableFuture> original) {
        if (TerrainHook.runInline()) {
            TerrainHook.markInlined();
            try {
                return CompletableFuture.completedFuture(supplier.get());
            } catch (Throwable t) {
                return CompletableFuture.failedFuture(t);
            }
        }
        return original.call(supplier, executor);
    }
}
