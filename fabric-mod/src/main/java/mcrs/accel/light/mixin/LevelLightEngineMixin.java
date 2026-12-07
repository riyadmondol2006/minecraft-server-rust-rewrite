package mcrs.accel.light.mixin;

import mcrs.accel.light.BridgeHolder;
import mcrs.accel.light.LightAccel;
import mcrs.accel.light.LightBridge;
import net.minecraft.server.level.ThreadedLevelLightEngine;
import net.minecraft.world.level.lighting.LevelLightEngine;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Unique;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfoReturnable;

/** Hands the propagation of a server light batch to the dimension's native bridge. */
@Mixin(LevelLightEngine.class)
public abstract class LevelLightEngineMixin implements BridgeHolder {
    @Unique
    private volatile LightBridge mcrs$bridge;
    @Unique
    private long mcrs$start;

    @Override
    public LightBridge mcrs$bridge() {
        return this.mcrs$bridge;
    }

    @Override
    public void mcrs$setBridge(LightBridge bridge) {
        this.mcrs$bridge = bridge;
    }

    @Inject(method = "runLightUpdates", at = @At("HEAD"), cancellable = true)
    private void mcrs$runNative(CallbackInfoReturnable<Integer> cir) {
        this.mcrs$start = System.nanoTime();
        LightBridge bridge = this.mcrs$bridge;
        if (bridge != null) {
            Integer count = LightAccel.runNative(bridge);
            if (count != null) {
                LightAccel.timing.propagation(System.nanoTime() - this.mcrs$start, true);
                cir.setReturnValue(count);
            }
        }
    }

    @Inject(method = "runLightUpdates", at = @At("RETURN"))
    private void mcrs$timeVanilla(CallbackInfoReturnable<Integer> cir) {
        if ((Object) this instanceof ThreadedLevelLightEngine) {
            LightAccel.timing.propagation(System.nanoTime() - this.mcrs$start, false);
        }
    }
}
