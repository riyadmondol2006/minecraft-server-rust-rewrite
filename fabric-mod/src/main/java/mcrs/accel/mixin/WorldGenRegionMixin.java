package mcrs.accel.mixin;

import mcrs.accel.FeatureHook;
import net.minecraft.core.BlockPos;
import net.minecraft.server.level.WorldGenRegion;
import net.minecraft.world.level.block.state.BlockState;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;

/**
 * Verification only: records the block writes of a vanilla decoration (in call order) while the
 * mod compares them with the native write log. Inactive (a thread-local null check) otherwise.
 */
@Mixin(WorldGenRegion.class)
abstract class WorldGenRegionMixin {
    @Inject(method = "setBlock(Lnet/minecraft/core/BlockPos;Lnet/minecraft/world/level/block/state/BlockState;II)Z", at = @At("HEAD"))
    private void mcrs_accel$recordSetBlock(BlockPos pos, BlockState state, int flags, int updateLimit, CallbackInfoReturnable<Boolean> cir) {
        FeatureHook.recordSetBlock(pos, state, flags);
    }
}
