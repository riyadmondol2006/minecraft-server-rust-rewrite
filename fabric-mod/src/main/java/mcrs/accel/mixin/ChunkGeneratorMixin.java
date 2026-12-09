package mcrs.accel.mixin;

import com.llamalad7.mixinextras.injector.wrapmethod.WrapMethod;
import com.llamalad7.mixinextras.injector.wrapoperation.Operation;
import java.util.concurrent.CompletableFuture;
import mcrs.accel.BiomeHook;
import mcrs.accel.FeatureHook;
import net.minecraft.world.level.WorldGenLevel;
import mcrs.accel.McrsBiomesHooked;
import net.minecraft.world.level.StructureManager;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.chunk.ChunkGenerator;
import net.minecraft.world.level.levelgen.RandomState;
import net.minecraft.world.level.levelgen.blending.Blender;
import org.spongepowered.asm.mixin.Mixin;

/**
 * Wraps (never replaces) {@code ChunkGenerator.createBiomes} (the {@code biomes} chunk status) and
 * {@code applyBiomeDecoration} (the {@code features} status):
 * other mods' changes stay in {@code original}, which runs whenever the native path does not apply.
 */
@Mixin(ChunkGenerator.class)
abstract class ChunkGeneratorMixin implements McrsBiomesHooked {
    @WrapMethod(method = "createBiomes")
    private CompletableFuture<ChunkAccess> mcrs_accel$createBiomes(RandomState randomState, Blender blender, StructureManager structureManager,
            ChunkAccess chunk, Operation<CompletableFuture<ChunkAccess>> original) {
        return BiomeHook.createBiomes((ChunkGenerator) (Object) this, randomState, blender, structureManager, chunk, original);
    }

    /** The {@code features} status: native decoration replayed through vanilla's region, else {@code original}. */
    @WrapMethod(method = "applyBiomeDecoration")
    private void mcrs_accel$applyBiomeDecoration(WorldGenLevel level, ChunkAccess chunk, StructureManager structureManager, Operation<Void> original) {
        FeatureHook.applyBiomeDecoration((ChunkGenerator) (Object) this, level, chunk, structureManager, original);
    }
}
