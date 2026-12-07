package mcrs.accel.light.mixin;

import it.unimi.dsi.fastutil.longs.LongArrayList;
import java.util.Arrays;
import mcrs.accel.light.PendingChanges;
import net.minecraft.world.level.lighting.ChunkSkyLightSources;
import org.spongepowered.asm.mixin.Mixin;
import org.spongepowered.asm.mixin.Unique;

/** The per-chunk change log of the native block mirror (see {@link PendingChanges}). */
@Mixin(ChunkSkyLightSources.class)
public abstract class ChunkSkyLightSourcesMixin implements PendingChanges {
    @Unique
    private static final int MCRS$MAX_PENDING = 4096;
    @Unique
    private long[] mcrs$pending;
    @Unique
    private int mcrs$count;
    @Unique
    private boolean mcrs$all;

    @Override
    public synchronized void mcrs$record(long pos) {
        if (this.mcrs$all) return;
        if (this.mcrs$pending == null) {
            this.mcrs$pending = new long[16];
        } else if (this.mcrs$count == this.mcrs$pending.length) {
            if (this.mcrs$count >= MCRS$MAX_PENDING) {
                mcrs$markAll();
                return;
            }
            this.mcrs$pending = Arrays.copyOf(this.mcrs$pending, this.mcrs$count * 2);
        }
        this.mcrs$pending[this.mcrs$count++] = pos;
    }

    @Override
    public synchronized void mcrs$markAll() {
        this.mcrs$all = true;
        this.mcrs$pending = null;
        this.mcrs$count = 0;
    }

    @Override
    public synchronized boolean mcrs$drain(LongArrayList out) {
        boolean all = this.mcrs$all;
        if (out != null && !all && this.mcrs$count > 0) out.addElements(out.size(), this.mcrs$pending, 0, this.mcrs$count);
        this.mcrs$all = false;
        this.mcrs$count = 0;
        if (this.mcrs$pending != null && this.mcrs$pending.length > 64) this.mcrs$pending = null;
        return all;
    }
}
