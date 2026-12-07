package mcrs.accel.light.mixin;

import mcrs.accel.light.LightAccel;
import mcrs.accel.light.PendingChanges;
import net.minecraft.core.BlockPos;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.ProtoChunk;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;

/**
 * Records writes into proto-chunks the light engine can already read: from status
 * {@code initialize_light} on, the light-relevant ones (where vanilla queues a light check, after
 * its sky-source update); at status {@code features}, every write (neighbours decorating into the
 * chunk; vanilla neither checks light nor updates sources there).
 */
@Mixin(ProtoChunk.class)
public abstract class ProtoChunkMixin {
    @Inject(method = "setBlockState", at = @At(value = "INVOKE",
            target = "Lnet/minecraft/world/level/lighting/LevelLightEngine;checkBlock(Lnet/minecraft/core/BlockPos;)V"))
    private void mcrs$recordLightChange(BlockPos pos, BlockState state, int flags, CallbackInfoReturnable<BlockState> cir) {
        if (LightAccel.recording) {
            ((PendingChanges) ((ProtoChunk) (Object) this).getSkyLightSources()).mcrs$record(pos.asLong());
        }
    }

    @Inject(method = "setBlockState", at = @At(value = "INVOKE",
            target = "Lnet/minecraft/world/level/chunk/LevelChunkSection;setBlockState(IIILnet/minecraft/world/level/block/state/BlockState;)Lnet/minecraft/world/level/block/state/BlockState;",
            shift = At.Shift.AFTER))
    private void mcrs$recordEarlyWrite(BlockPos pos, BlockState state, int flags, CallbackInfoReturnable<BlockState> cir) {
        if (LightAccel.recording) {
            ProtoChunk self = (ProtoChunk) (Object) this;
            ChunkStatus status = self.getPersistedStatus();
            if (status.isOrAfter(ChunkStatus.FEATURES) && !status.isOrAfter(ChunkStatus.INITIALIZE_LIGHT)) {
                ((PendingChanges) self.getSkyLightSources()).mcrs$record(pos.asLong());
            }
        }
    }
}
