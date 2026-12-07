package mcrs.accel.light.mixin;

import mcrs.accel.light.LightAccel;
import net.minecraft.server.level.ChunkMap;
import net.minecraft.server.level.ChunkTaskDispatcher;
import net.minecraft.server.level.ThreadedLevelLightEngine;
import net.minecraft.util.thread.ConsecutiveExecutor;
import net.minecraft.world.level.chunk.LightChunkGetter;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Unique;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

/** Creates the dimension's bridge with its engine, and times whole light batches (both modes). */
@Mixin(ThreadedLevelLightEngine.class)
public abstract class ThreadedLevelLightEngineMixin {
    @Unique
    private long mcrs$batchStart;

    @Inject(method = "<init>", at = @At("RETURN"))
    private void mcrs$attach(LightChunkGetter chunks, ChunkMap chunkMap, boolean hasSkyLight, ConsecutiveExecutor executor,
            ChunkTaskDispatcher dispatcher, CallbackInfo ci) {
        LightAccel.attach((ThreadedLevelLightEngine) (Object) this, chunks);
    }

    @Inject(method = "runUpdate", at = @At("HEAD"))
    private void mcrs$batchStart(CallbackInfo ci) {
        this.mcrs$batchStart = System.nanoTime();
    }

    @Inject(method = "runUpdate", at = @At("RETURN"))
    private void mcrs$batchEnd(CallbackInfo ci) {
        LightAccel.timing.batch(System.nanoTime() - this.mcrs$batchStart);
    }
}
