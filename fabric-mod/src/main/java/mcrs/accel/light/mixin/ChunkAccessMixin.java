package mcrs.accel.light.mixin;

import mcrs.accel.light.LightAccel;
import mcrs.accel.light.PendingChanges;
import net.minecraft.world.level.chunk.ChunkAccess;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

/** Sky sources were recomputed from the blocks: the mirror re-reads the whole chunk. */
@Mixin(ChunkAccess.class)
public abstract class ChunkAccessMixin {
    @Inject(method = "initializeLightSources", at = @At("RETURN"))
    private void mcrs$sourcesRecomputed(CallbackInfo ci) {
        if (LightAccel.recording) {
            ((PendingChanges) ((ChunkAccess) (Object) this).getSkyLightSources()).mcrs$markAll();
        }
    }
}
