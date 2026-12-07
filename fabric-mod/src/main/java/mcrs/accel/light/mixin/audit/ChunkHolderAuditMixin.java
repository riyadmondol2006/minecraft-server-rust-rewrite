package mcrs.accel.light.mixin.audit;

import java.util.BitSet;
import mcrs.accel.light.PacketAudit;
import net.minecraft.server.level.ChunkHolder;
import net.minecraft.world.level.chunk.LevelChunk;
import net.minecraft.world.level.lighting.LevelLightEngine;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Shadow;
import org.spongepowered.asm.mixin.injection.At;
import org.spongepowered.asm.mixin.injection.Inject;
import org.spongepowered.asm.mixin.injection.callback.CallbackInfo;

/**
 * Verification only (applied when {@code -Dmcrs.accel.light.packetEvents=<file>} is set): digest of
 * every {@code ClientboundLightUpdatePacket} payload the chunk holder is about to send.
 */
@Mixin(ChunkHolder.class)
public abstract class ChunkHolderAuditMixin {
    @Shadow
    private BitSet skyChangedLightSectionFilter;
    @Shadow
    private BitSet blockChangedLightSectionFilter;
    @Shadow
    private LevelLightEngine lightEngine;

    @Inject(method = "broadcastChanges", at = @At("HEAD"))
    private void mcrs$auditLightPacket(LevelChunk chunk, CallbackInfo ci) {
        PacketAudit.record(chunk.getPos(), this.lightEngine, this.skyChangedLightSectionFilter, this.blockChangedLightSectionFilter);
    }
}
