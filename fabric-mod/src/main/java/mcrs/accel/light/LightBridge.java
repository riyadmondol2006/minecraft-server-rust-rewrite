package mcrs.accel.light;

import it.unimi.dsi.fastutil.longs.Long2ObjectMap;
import it.unimi.dsi.fastutil.longs.Long2ObjectOpenHashMap;
import it.unimi.dsi.fastutil.longs.LongArrayFIFOQueue;
import it.unimi.dsi.fastutil.longs.LongArrayList;
import it.unimi.dsi.fastutil.longs.LongIterator;
import it.unimi.dsi.fastutil.longs.LongOpenHashSet;
import it.unimi.dsi.fastutil.longs.LongSet;
import it.unimi.dsi.fastutil.objects.ObjectIterator;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import net.minecraft.core.BlockPos;
import net.minecraft.core.SectionPos;
import net.minecraft.util.BitStorage;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.LevelHeightAccessor;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.chunk.DataLayer;
import net.minecraft.world.level.chunk.GlobalPalette;
import net.minecraft.world.level.chunk.LevelChunkSection;
import net.minecraft.world.level.chunk.LightChunk;
import net.minecraft.world.level.chunk.LightChunkGetter;
import net.minecraft.world.level.chunk.Palette;
import net.minecraft.world.level.chunk.PalettedContainer;
import net.minecraft.world.level.lighting.ChunkSkyLightSources;
import net.minecraft.world.level.lighting.DataLayerStorageMap;
import net.minecraft.world.level.lighting.LayerLightSectionStorage;
import net.minecraft.world.level.lighting.LevelLightEngine;
import net.minecraft.world.level.lighting.LightEngine;
import net.minecraft.world.level.lighting.SkyLightSectionStorage;

/**
 * One dimension's native light propagation. Replaces the propagation half of vanilla
 * {@code LightEngine.runLightUpdates} (checkNode over {@code blockNodesToCheck}, the decrease and
 * increase queues) for both layers; everything else stays vanilla: the light tasks, section
 * states, queued/retained data, enabling, {@code markNewInconsistencies}, {@code swapSectionMap}.
 *
 * <p>Before each batch the native mirror is brought up to the Java state the propagation reads:
 * layers changed by vanilla since the last batch ({@code changedSections}, plus what the last
 * {@code markNewInconsistencies} touched), {@code columnsWithSources}, sky {@code topSections} /
 * {@code currentLowestY}, and the blocks and {@code ChunkSkyLightSources} of every chunk within
 * two chunks of the batch's work (the furthest a batch can read: decreases reach 15 blocks, the
 * re-increases from their border 15 more). After the native run, the layers it wrote are
 * installed with vanilla's copy-on-write rules and the affected sections are reported as vanilla
 * would. Only called on vanilla's light thread.
 */
public final class LightBridge implements AutoCloseable {
    private static final int SECTION_LONGS = DataLayer.SIZE / 8;
    private static final int READ_RADIUS = 2;
    private static final int SWEEP_EVERY_RUNS = 256;
    private static final int FORGET_AFTER_RUNS = 1024;
    /** Testing only: fail the n-th native batch after the sync (exercises the fallback path). */
    private static final long DEBUG_FAIL_AT = Long.getLong("mcrs.accel.light.debugFailAt", -1);

    final String dimension;
    private final LightEngine<?, ?>[] engines;
    private final LayerLightSectionStorage<?>[] storages;
    private final LightChunkGetter chunks;
    private final boolean hasSky;
    private final int sectionCount;
    private long handle;

    private final Long2ObjectOpenHashMap<Mirrored> mirror = new Long2ObjectOpenHashMap<>();
    private final LongOpenHashSet[] pendingKeys = {new LongOpenHashSet(), new LongOpenHashSet()};
    private final LongArrayList lightLog = new LongArrayList();
    private final Records rec = new Records();
    private final LongArrayList changedPositions = new LongArrayList();
    private final LongOpenHashSet seeds = new LongOpenHashSet();
    private final LongOpenHashSet area = new LongOpenHashSet();
    private final LongOpenHashSet columns = new LongOpenHashSet();
    private long runs;

    final Stats stats = new Stats();

    private static final class Mirrored {
        final LevelChunkSection[] sections;
        final ChunkSkyLightSources sources;
        long lastUsed;

        Mirrored(LevelChunkSection[] sections, ChunkSkyLightSources sources, long lastUsed) {
            this.sections = sections;
            this.sources = sources;
            this.lastUsed = lastUsed;
        }
    }

    /** Counters (written on the light thread, read racily by the status command). */
    static final class Stats {
        volatile long batches, nativeBatches, nanos, nativeNanos, syncNanos, queueEntries;
        volatile long fullSnapshots, blockUpdates, layersSent, layersWritten;
    }

    LightBridge(LevelLightEngine engine, LightChunkGetter chunks, String dimension) {
        this.dimension = dimension;
        this.chunks = chunks;
        this.hasSky = engine.skyEngine != null;
        if (engine.blockEngine == null) throw new IllegalStateException("no block light engine");
        this.engines = hasSky ? new LightEngine<?, ?>[] {engine.blockEngine, engine.skyEngine} : new LightEngine<?, ?>[] {engine.blockEngine};
        this.storages = new LayerLightSectionStorage<?>[engines.length];
        for (int i = 0; i < engines.length; i++) storages[i] = engines[i].storage;
        if (hasSky && !(storages[1].updatingSectionData instanceof SkyLightSectionStorage.SkyDataLayerStorageMap)) {
            throw new IllegalStateException("unexpected sky storage " + storages[1].updatingSectionData.getClass().getName());
        }
        LevelHeightAccessor height = chunks.getLevel();
        this.sectionCount = height.getSectionsCount();
        LightTable t = LightTable.get();
        this.handle = NativeLight.nativeCreate(height.getMinY(), height.getHeight(), hasSky, t.props, t.faces, t.occludes, t.faceCount, t.bedrock, t.air);
        if (handle == 0) throw new IllegalStateException("native engine returned no handle");
        for (LayerLightSectionStorage<?> s : storages) ((LightLogHolder) s).mcrs$setLightLog(lightLog);
    }

    /**
     * Replaces vanilla {@code LevelLightEngine.runLightUpdates}. Returns the processed queue entries,
     * or null if this batch is left to vanilla (acceleration off, or a failure: the Java work sets
     * are then restored untouched and acceleration is disabled).
     */
    synchronized Integer run() {
        if (!LightAccel.active() || handle == 0) return null;
        long t0 = System.nanoTime();
        int n = engines.length;
        long[][] nodes = new long[n][];
        long[][] dec = new long[n][];
        long[][] inc = new long[n][];
        boolean work = false;
        for (int li = 0; li < n; li++) {
            LightEngine<?, ?> e = engines[li];
            nodes[li] = inIterationOrder(e.blockNodesToCheck);
            dec[li] = drain(e.decreaseQueue);
            inc[li] = drain(e.increaseQueue);
            work |= nodes[li].length > 0 || dec[li].length > 0 || inc[li].length > 0;
        }
        boolean installing = false;
        try {
            int count = 0;
            if (work) {
                rec.reset();
                runs++;
                if (runs % SWEEP_EVERY_RUNS == 0) forgetUnused();
                syncChunks(nodes, dec, inc);
                for (int li = 0; li < n; li++) syncLayers(li);
                syncLightOn();
                for (int li = 0; li < n; li++) {
                    if (nodes[li].length == 0 && dec[li].length == 0 && inc[li].length == 0) continue;
                    rec.put(Records.TAG_PROPAGATE, li, dec[li].length / 2, inc[li].length / 2);
                    rec.put(nodes[li].length);
                    rec.putAll(dec[li], 0, dec[li].length);
                    rec.putAll(inc[li], 0, inc[li].length);
                    rec.putAll(nodes[li], 0, nodes[li].length);
                }
                long t1 = System.nanoTime();
                if (runs == DEBUG_FAIL_AT) throw new IllegalStateException("injected failure (mcrs.accel.light.debugFailAt)");
                long[] out = NativeLight.nativeRun(handle, rec.data, rec.size);
                long t2 = System.nanoTime();
                int[][] layout = validate(out);
                installing = true;
                for (int li = 0; li < n; li++) {
                    if (layout[li] != null) count += install(li, out, layout[li]);
                    tail(li, true);
                }
                stats.syncNanos += t1 - t0;
                stats.nativeNanos += t2 - t1;
                stats.nativeBatches++;
                stats.queueEntries += count;
            } else {
                installing = true;
                for (int li = 0; li < n; li++) tail(li, false);
            }
            stats.batches++;
            stats.nanos += System.nanoTime() - t0;
            return count;
        } catch (Throwable t) {
            if (installing) {
                LightAccel.fail(dimension + ": installing native light results failed (" + t + ")");
            } else {
                LightAccel.fail(dimension + ": native light propagation failed (" + t + ")");
            }
            for (int li = 0; li < n; li++) {
                LongArrayFIFOQueue d = engines[li].decreaseQueue;
                LongArrayFIFOQueue in = engines[li].increaseQueue;
                d.clear();
                in.clear();
                for (long v : dec[li]) d.enqueue(v);
                for (long v : inc[li]) in.enqueue(v);
            }
            return null;
        }
    }

    // ---- inputs ---------------------------------------------------------------------------

    private static long[] inIterationOrder(LongOpenHashSet set) {
        long[] out = new long[set.size()];
        int i = 0;
        for (LongIterator it = set.iterator(); it.hasNext(); ) out[i++] = it.nextLong();
        return out;
    }

    private static long[] drain(LongArrayFIFOQueue q) {
        long[] out = new long[q.size()];
        for (int i = 0; i < out.length; i++) out[i] = q.dequeueLong();
        return out;
    }

    private void seed(long blockPos) {
        seeds.add(ChunkPos.pack(BlockPos.getX(blockPos) >> 4, BlockPos.getZ(blockPos) >> 4));
    }

    private void syncChunks(long[][] nodes, long[][] dec, long[][] inc) {
        seeds.clear();
        area.clear();
        for (int li = 0; li < nodes.length; li++) {
            for (long v : nodes[li]) seed(v);
            for (int i = 0; i < dec[li].length; i += 2) seed(dec[li][i]);
            for (int i = 0; i < inc[li].length; i += 2) seed(inc[li][i]);
        }
        for (LongIterator it = seeds.iterator(); it.hasNext(); ) {
            long s = it.nextLong();
            int x = ChunkPos.getX(s), z = ChunkPos.getZ(s);
            for (int dx = -READ_RADIUS; dx <= READ_RADIUS; dx++) {
                for (int dz = -READ_RADIUS; dz <= READ_RADIUS; dz++) area.add(ChunkPos.pack(x + dx, z + dz));
            }
        }
        for (LongIterator it = area.iterator(); it.hasNext(); ) syncChunk(it.nextLong());
    }

    /** vanilla {@code getChunkForLighting} for one chunk, brought into the native mirror. */
    private void syncChunk(long key) {
        int x = ChunkPos.getX(key), z = ChunkPos.getZ(key);
        LightChunk light = chunks.getChunkForLighting(x, z);
        if (light == null) {
            mirror.remove(key);
            rec.put(Records.TAG_CHUNK_ABSENT, key);
            return;
        }
        if (!(light instanceof ChunkAccess chunk)) throw new IllegalStateException("light chunk " + light.getClass().getName() + " is not a ChunkAccess");
        LevelChunkSection[] sections = chunk.getSections();
        ChunkSkyLightSources sources = chunk.getSkyLightSources();
        PendingChanges pending = (PendingChanges) sources;
        Mirrored m = mirror.get(key);
        if (m == null || m.sections != sections || m.sources != sources) {
            pending.mcrs$drain(null);
            snapshot(key, sections, sources);
            mirror.put(key, new Mirrored(sections, sources, runs));
            return;
        }
        m.lastUsed = runs;
        changedPositions.clear();
        if (pending.mcrs$drain(changedPositions)) {
            snapshot(key, sections, sources);
            return;
        }
        rec.put(Records.TAG_CHUNK_KEEP, key);
        for (int i = 0; i < changedPositions.size(); i++) {
            long pos = changedPositions.getLong(i);
            int bx = BlockPos.getX(pos), by = BlockPos.getY(pos), bz = BlockPos.getZ(pos);
            int si = chunk.getSectionIndex(by);
            if (si < 0 || si >= sections.length) continue;
            rec.put(Records.TAG_BLOCK, pos, stateId(sections[si].getBlockState(bx & 15, by & 15, bz & 15)));
            if (hasSky) rec.put(Records.TAG_SOURCE_COLUMN, pos, sources.getLowestSourceY(bx & 15, bz & 15));
        }
        stats.blockUpdates += changedPositions.size();
    }

    private void snapshot(long key, LevelChunkSection[] sections, ChunkSkyLightSources sources) {
        if (sections.length != sectionCount) throw new IllegalStateException("chunk with " + sections.length + " sections, expected " + sectionCount);
        rec.put(Records.TAG_CHUNK, key);
        for (LevelChunkSection section : sections) {
            PalettedContainer.Data<BlockState> data = section.getStates().data;
            BitStorage storage = data.storage();
            Palette<BlockState> palette = data.palette();
            int bits = storage.getBits();
            if (bits == 0) {
                rec.put(Records.SECTION_SINGLE | 1L << 16, stateId(palette.valueFor(0)));
                continue;
            }
            long[] raw = storage.getRaw();
            if (palette instanceof GlobalPalette) {
                rec.put(Records.SECTION_DIRECT | (long) bits << 8 | (long) raw.length << 32);
            } else {
                int size = palette.getSize();
                rec.put(Records.SECTION_INDIRECT | (long) bits << 8 | (long) size << 16 | (long) raw.length << 32);
                for (int i = 0; i < size; i++) rec.put(stateId(palette.valueFor(i)));
            }
            rec.putAll(raw, 0, raw.length);
        }
        if (hasSky) {
            for (int z = 0; z < 16; z++) {
                for (int x = 0; x < 16; x++) rec.put(sources.getLowestSourceY(x, z));
            }
        }
        stats.fullSnapshots++;
    }

    private static int stateId(BlockState state) {
        int id = Block.BLOCK_STATE_REGISTRY.getId(state);
        if (id < 0) throw new IllegalStateException("unregistered block state " + state);
        return id;
    }

    /** Drop mirrored chunks no batch has read for a while (bounded native memory). */
    private void forgetUnused() {
        for (ObjectIterator<Long2ObjectMap.Entry<Mirrored>> it = mirror.long2ObjectEntrySet().fastIterator(); it.hasNext(); ) {
            Long2ObjectMap.Entry<Mirrored> e = it.next();
            if (runs - e.getValue().lastUsed > FORGET_AFTER_RUNS) {
                rec.put(Records.TAG_CHUNK_FORGET, e.getLongKey());
                it.remove();
            }
        }
    }

    @SuppressWarnings("unchecked")
    private static Long2ObjectOpenHashMap<DataLayer> layers(LayerLightSectionStorage<?> storage) {
        return ((DataLayerStorageMap<?>) storage.updatingSectionData).map;
    }

    private void syncLayers(int li) {
        LayerLightSectionStorage<?> storage = storages[li];
        Long2ObjectOpenHashMap<DataLayer> map = layers(storage);
        LongSet changed = storage.changedSections;
        LongOpenHashSet pending = pendingKeys[li];
        boolean sky = li == 1;
        columns.clear();
        for (LongIterator it = changed.iterator(); it.hasNext(); ) {
            long key = it.nextLong();
            putLayer(li, key, map.get(key));
            if (sky) columns.add(SectionPos.getZeroNode(key));
        }
        for (LongIterator it = pending.iterator(); it.hasNext(); ) {
            long key = it.nextLong();
            if (changed.contains(key)) continue;
            putLayer(li, key, map.get(key));
            if (sky) columns.add(SectionPos.getZeroNode(key));
        }
        pending.clear();
        if (sky) {
            SkyLightSectionStorage.SkyDataLayerStorageMap m = (SkyLightSectionStorage.SkyDataLayerStorageMap) storage.updatingSectionData;
            for (LongIterator it = columns.iterator(); it.hasNext(); ) {
                long zero = it.nextLong();
                boolean present = m.topSections.containsKey(zero);
                rec.put(Records.TAG_SKY_TOP, ChunkPos.pack(SectionPos.x(zero), SectionPos.z(zero)), present ? 1 : 0, present ? m.topSections.get(zero) : 0);
            }
            rec.put(Records.TAG_LOWEST_Y, m.currentLowestY);
        }
    }

    private void putLayer(int li, long key, DataLayer layer) {
        stats.layersSent++;
        if (layer == null) {
            rec.put(Records.TAG_LAYER, li, key, Records.LAYER_ABSENT);
        } else if (layer.data == null) {
            rec.put(Records.TAG_LAYER, li, key, Records.LAYER_FILLED);
            rec.put(layer.defaultValue);
        } else {
            rec.put(Records.TAG_LAYER, li, key, Records.LAYER_DATA);
            rec.putAll(bytesToLongs(layer.data), 0, SECTION_LONGS);
        }
    }

    private final long[] layerLongs = new long[SECTION_LONGS];

    private long[] bytesToLongs(byte[] bytes) {
        ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN).asLongBuffer().get(layerLongs);
        return layerLongs;
    }

    /** {@code columnsWithSources} of every column whose flag vanilla set since the last batch. */
    private void syncLightOn() {
        long[] zeros;
        synchronized (lightLog) {
            if (lightLog.isEmpty()) return;
            zeros = new LongOpenHashSet(lightLog).toLongArray();
            lightLog.clear();
        }
        for (long zero : zeros) {
            boolean on = storages[0].lightOnInColumn(zero);
            if (hasSky && storages[1].lightOnInColumn(zero) != on) {
                throw new IllegalStateException("block and sky light disagree on whether column " + SectionPos.of(zero) + " is enabled");
            }
            rec.put(Records.TAG_LIGHT_ON, ChunkPos.pack(SectionPos.x(zero), SectionPos.z(zero)), on ? 1 : 0);
        }
    }

    // ---- results --------------------------------------------------------------------------

    /**
     * Checks the native output before anything is changed: per layer {offset of the written block,
     * #written, offset of the affected keys, #affected, processed entries}.
     */
    private int[][] validate(long[] out) {
        int[][] layout = new int[engines.length][];
        int p = 0;
        while (p < out.length) {
            if (p + 4 > out.length) throw new IllegalStateException("truncated native result");
            int li = (int) out[p];
            long count = out[p + 1];
            long written = out[p + 2];
            long affected = out[p + 3];
            if (li < 0 || li >= engines.length || layout[li] != null || count < 0 || count > Integer.MAX_VALUE || written < 0 || affected < 0) {
                throw new IllegalStateException("malformed native result header");
            }
            int w = p + 4;
            long end = w + written * (1 + SECTION_LONGS) + affected;
            if (end > out.length) throw new IllegalStateException("truncated native result");
            Long2ObjectOpenHashMap<DataLayer> map = layers(storages[li]);
            for (int i = 0; i < written; i++) {
                long key = out[w + i * (1 + SECTION_LONGS)];
                if (map.get(key) == null) throw new IllegalStateException("native wrote " + SectionPos.of(key) + ", which has no layer in Java");
            }
            layout[li] = new int[] {w, (int) written, (int) (w + written * (1 + SECTION_LONGS)), (int) affected, (int) count};
            p = (int) end;
        }
        return layout;
    }

    /** vanilla {@code setStoredLevel} effects of the native run: layers (copy-on-write) and affected sections. */
    private int install(int li, long[] out, int[] layout) {
        LayerLightSectionStorage<?> storage = storages[li];
        DataLayerStorageMap<?> updating = storage.updatingSectionData;
        Long2ObjectOpenHashMap<DataLayer> map = layers(storage);
        LongSet changed = storage.changedSections;
        int p = layout[0];
        for (int i = 0; i < layout[1]; i++, p += 1 + SECTION_LONGS) {
            long key = out[p];
            byte[] target;
            if (changed.contains(key)) {
                // already copied in this batch (or created by it): vanilla writes into that object
                target = map.get(key).getData();
            } else {
                target = new byte[DataLayer.SIZE];
                map.put(key, new DataLayer(target));
                changed.add(key);
            }
            ByteBuffer.wrap(target).order(ByteOrder.LITTLE_ENDIAN).asLongBuffer().put(out, p + 1, SECTION_LONGS);
        }
        updating.clearCache();
        LongSet affected = storage.sectionsAffectedByLightUpdates;
        for (int i = 0, a = layout[2]; i < layout[3]; i++) affected.add(out[a + i]);
        stats.layersWritten += layout[1];
        return layout[4];
    }

    /** The rest of vanilla {@code runLightUpdates}; remembers what the native mirror must re-read. */
    @SuppressWarnings({"rawtypes", "unchecked"})
    private void tail(int li, boolean synced) {
        LightEngine<?, ?> engine = engines[li];
        LayerLightSectionStorage storage = storages[li];
        LongOpenHashSet pending = pendingKeys[li];
        engine.blockNodesToCheck.clear();
        engine.blockNodesToCheck.trim(512);
        engine.clearChunkCache();
        if (storage.hasInconsistencies) {
            pending.addAll(storage.toRemove);
            Long2ObjectMap<DataLayer> queued = storage.queuedSections;
            synchronized (queued) {
                pending.addAll(queued.keySet());
            }
        }
        storage.markNewInconsistencies((LightEngine) engine);
        if (!synced) pending.addAll(storage.changedSections);
        storage.swapSectionMap();
    }

    long[] nativeStats() {
        if (handle == 0) return new long[7];
        try {
            return NativeLight.nativeStats(handle);
        } catch (RuntimeException e) {
            return new long[7];
        }
    }

    int mirroredChunks() {
        return mirror.size();
    }

    @Override
    public synchronized void close() {
        if (handle != 0) {
            long h = handle;
            handle = 0;
            NativeLight.nativeDestroy(h);
        }
        for (LayerLightSectionStorage<?> s : storages) ((LightLogHolder) s).mcrs$setLightLog(null);
        mirror.clear();
    }
}
