package mcrs.accel.light.mixin;

import it.unimi.dsi.fastutil.longs.LongArrayList;
import mcrs.accel.light.LightLogHolder;
import net.minecraft.world.level.lighting.LayerLightSectionStorage;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Unique;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

/** Logs the columns whose {@code columnsWithSources} flag vanilla sets (for the native mirror). */
@Mixin(LayerLightSectionStorage.class)
public abstract class LayerLightSectionStorageMixin implements LightLogHolder {
    @Unique
    private volatile LongArrayList mcrs$lightLog;

    @Override
    public void mcrs$setLightLog(LongArrayList log) {
        this.mcrs$lightLog = log;
    }

    @Inject(method = "setLightEnabled", at = @At("HEAD"))
    private void mcrs$logLightOn(long zeroNode, boolean enable, CallbackInfo ci) {
        LongArrayList log = this.mcrs$lightLog;
        if (log != null) {
            synchronized (log) {
                log.add(zeroNode);
            }
        }
    }
}
