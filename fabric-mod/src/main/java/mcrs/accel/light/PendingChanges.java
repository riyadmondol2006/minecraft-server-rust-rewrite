package mcrs.accel.light;

import it.unimi.dsi.fastutil.longs.LongArrayList;

/**
 * Block positions of a chunk whose light-relevant state changed since the light thread last
 * mirrored it. Implemented on {@code ChunkSkyLightSources}, the one object a chunk shares across
 * its proto, level and imposter forms. Writers record after the write (and after vanilla's own
 * sky-source update); the light thread drains before reading the live chunk.
 */
public interface PendingChanges {
    /** A changed block (packed {@code BlockPos}). */
    void mcrs$record(long pos);

    /** Everything may have changed (sources recomputed, or too many positions). */
    void mcrs$markAll();

    /** Move the recorded positions into {@code out} (may be null); returns true if everything changed. */
    boolean mcrs$drain(LongArrayList out);
}
