package mcrs.accel;

import com.llamalad7.mixinextras.injector.wrapoperation.Operation;
import it.unimi.dsi.fastutil.longs.LongArrayList;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.Objects;
import java.util.Optional;
import java.util.Set;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Holder;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.level.WorldGenRegion;
import net.minecraft.util.RandomSource;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.StructureManager;
import net.minecraft.world.level.WorldGenLevel;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.entity.BeehiveBlockEntity;
import net.minecraft.world.level.block.entity.BlockEntity;
import net.minecraft.world.level.block.entity.BrushableBlockEntity;
import net.minecraft.world.level.block.entity.RandomizableContainerBlockEntity;
import net.minecraft.world.level.block.entity.SpawnerBlockEntity;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.chunk.ChunkGenerator;
import net.minecraft.world.level.chunk.GlobalPalette;
import net.minecraft.world.level.chunk.LevelChunkSection;
import net.minecraft.world.level.chunk.Palette;
import net.minecraft.world.level.chunk.PalettedContainer;
import net.minecraft.world.level.chunk.PalettedContainerRO;
import net.minecraft.world.level.chunk.ProtoChunk;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.level.levelgen.structure.Structure;
import net.minecraft.world.level.material.Fluid;
import net.minecraft.world.level.material.Fluids;
import net.minecraft.world.ticks.ProtoChunkTicks;
import net.minecraft.world.ticks.SavedTick;
import net.minecraft.util.BitStorage;
import it.unimi.dsi.fastutil.longs.LongSet;

/**
 * {@code ChunkGenerator.applyBiomeDecoration} wrapper (the {@code features} chunk status). The
 * decoration runs natively on a snapshot of the 3x3 neighbourhood; its ordered write log (block
 * writes with their flags, scheduled ticks) is replayed through vanilla's own
 * {@link WorldGenRegion} methods, then the block entities features filled in get their data.
 * Chunks referenced by structures, and anything the native path reports it cannot reproduce, run
 * {@code original}.
 */
public final class FeatureHook {
    private FeatureHook() {}

    static final long IN_MAGIC = 0x4d434631L;
    static final long OUT_MAGIC = 0x4d434731L;
    static final long RAW_SECTION = -1;
    static final int OP_BLOCK = 1, OP_BLOCK_TICK = 2, OP_FLUID_TICK = 3, OP_SECTION = 4, OP_POST_PROCESS = 5;
    static final int BE_REALIZED = 0, BE_LOOT = 1, BE_SPAWNER = 2, BE_BEES = 3;
    static final Fluid[] FLUIDS = {Fluids.WATER, Fluids.LAVA, Fluids.FLOWING_WATER, Fluids.FLOWING_LAVA};
    static final String[] STATUS = {"ok", "read or write outside the 3x3 area", "unported feature behaviour", "entities placed",
            "unsupported block-entity data", "no placed features loaded"};

    /** Set on this thread while a verification records vanilla's writes (null = not recording). */
    private static final ThreadLocal<LongArrayList> RECORD = new ThreadLocal<>();
    /** Number of threads recording; vanilla's setBlock path only reads this volatile otherwise. */
    private static final java.util.concurrent.atomic.AtomicInteger RECORDING = new java.util.concurrent.atomic.AtomicInteger();

    /** Called by the {@code WorldGenRegion.setBlock} recorder mixin. */
    public static void recordSetBlock(BlockPos pos, BlockState state, int flags) {
        if (RECORDING.get() == 0) return;
        LongArrayList r = RECORD.get();
        if (r != null) {
            r.add(pos.asLong());
            BlockStateTable t = McrsAccel.states();
            r.add(((long) flags << 32) | ((t == null ? -1 : t.idOf(state)) & 0xffffffffL));
        }
    }

    @SuppressWarnings("deprecation") // WorldGenRegion.getLevel: the level owning the region (vanilla uses it the same way)
    public static void applyBiomeDecoration(ChunkGenerator self, WorldGenLevel level, ChunkAccess chunk, StructureManager structureManager,
            Operation<Void> original) {
        TerrainAccelerator acc = McrsAccel.featuresDisabled == null && level instanceof WorldGenRegion r
                ? McrsAccel.accelerator(r.getLevel().getChunkSource().randomState()) : null;
        if (acc == null || acc.generator != self || !acc.featuresActive()) {
            original.call(level, chunk, structureManager);
            return;
        }
        Stats st = acc.featureStats;
        WorldGenRegion region = (WorldGenRegion) level;
        String why;
        long[] input = null;
        try {
            why = precheck(acc, region, chunk);
            if (why == null) {
                input = encode(acc, region, chunk.getPos());
                if (input == null) why = "block state or biome without native counterpart";
            }
        } catch (Throwable t) {
            why = "precheck error: " + t.getClass().getSimpleName();
        }
        if (why != null) {
            st.fallback(why);
            original.call(level, chunk, structureManager);
            return;
        }
        long t0 = System.nanoTime();
        long[] out;
        try {
            out = NativeBridge.decorate(acc.handle, input);
        } catch (RuntimeException e) {
            st.nativeErrors.increment();
            if (st.nativeErrors.sum() >= McrsAccel.config.maxNativeErrors) acc.disableFeatures(McrsAccel.config.maxNativeErrors + " native errors, last: " + e.getMessage());
            McrsAccel.LOG.warn("[mcrs-accel] native features failed for {} {} ({}); using vanilla for this chunk", acc.dimension, chunk.getPos(), e.getMessage());
            st.fallback("native error");
            original.call(level, chunk, structureManager);
            return;
        }
        long nativeNanos = System.nanoTime() - t0;
        Plan plan;
        try {
            plan = Plan.decode(acc, out);
        } catch (Throwable t) {
            st.fallback("bad native output: " + t.getMessage());
            original.call(level, chunk, structureManager);
            return;
        }
        if (plan.status != 0) {
            st.fallback(plan.status < STATUS.length ? STATUS[(int) plan.status] : "status " + plan.status);
            original.call(level, chunk, structureManager);
            return;
        }
        int verify = acc.takeFeatureVerification();
        if (verify != TerrainAccelerator.NO_VERIFY) {
            // vanilla decorates the real chunks (they keep vanilla's result); its writes are compared with the plan
            LongArrayList rec = new LongArrayList();
            List<List<SavedTick<Block>>> ticksBefore = tickLists(region, chunk.getPos(), true);
            List<List<SavedTick<Fluid>>> fluidBefore = tickLists(region, chunk.getPos(), false);
            RECORD.set(rec);
            RECORDING.incrementAndGet();
            long v0 = System.nanoTime();
            try {
                original.call(level, chunk, structureManager);
            } finally {
                RECORDING.decrementAndGet();
                RECORD.remove();
            }
            long vanillaNanos = System.nanoTime() - v0;
            String diff = plan.compare(acc, region, chunk.getPos(), rec, ticksBefore, fluidBefore);
            if (diff == null) {
                // the whole state of the nine chunks: native result of the same input vs what vanilla left
                long[] after = encode(acc, region, chunk.getPos());
                diff = after == null ? "state after vanilla has no native counterpart" : NativeBridge.compareDecoration(acc.handle, input, after);
            }
            if (diff != null) {
                st.fallback("verification mismatch (vanilla result kept)");
                String msg = "feature verification against vanilla failed in chunk " + chunk.getPos() + ": " + diff;
                if (acc.disableOnMismatch) acc.disableFeatures(msg);
                else McrsAccel.LOG.warn("[mcrs-accel] {} ({})", msg, acc.dimension);
            } else {
                st.verified.increment();
                st.sampled.increment();
                st.sampleVanillaNanos.add(vanillaNanos);
                st.sampleNativeNanos.add(nativeNanos);
            }
            return;
        }
        long a0 = System.nanoTime();
        plan.apply(region);
        st.accelerated.increment();
        st.nativeNanos.add(nativeNanos);
        st.acceleratedNanos.add(nativeNanos + System.nanoTime() - a0);
    }

    /** Null = the native path applies. */
    private static String precheck(TerrainAccelerator acc, WorldGenRegion region, ChunkAccess chunk) {
        if (region.getClass() != WorldGenRegion.class) return "not a vanilla WorldGenRegion";
        if (chunk.getClass() != ProtoChunk.class) return "not a plain ProtoChunk";
        if (chunk.isUpgrading() || ((ProtoChunk) chunk).getBelowZeroRetrogen() != null) return "upgrading old chunk";
        if (SharedConstants.debugVoidTerrain(chunk.getPos())) return "debug void terrain";
        for (Map.Entry<Structure, LongSet> e : chunk.getAllReferences().entrySet()) {
            if (!e.getValue().isEmpty()) return "structure references (structures stay vanilla)";
        }
        ChunkPos c = chunk.getPos();
        for (int dz = -1; dz <= 1; dz++) {
            for (int dx = -1; dx <= 1; dx++) {
                ChunkAccess n = region.getChunk(c.x() + dx, c.z() + dz);
                if (n.getClass() != ProtoChunk.class) return "neighbour is not a plain ProtoChunk";
                if (n.getMinY() != acc.minY || n.getHeight() != acc.height) return "chunk height differs from level";
                if (!n.getPersistedStatus().isOrAfter(ChunkStatus.TERRAIN)) return "neighbour before terrain";
            }
        }
        return null;
    }

    /** The snapshot (format: {@code mc_jni::features}); null if a state or biome has no native id. */
    private static long[] encode(TerrainAccelerator acc, WorldGenRegion region, ChunkPos c) {
        BlockStateTable table = acc.states;
        LongArrayList v = new LongArrayList(1 << 16);
        v.add(IN_MAGIC);
        v.add(c.x());
        v.add(c.z());
        v.add(0);
        for (int dz = -1; dz <= 1; dz++) {
            for (int dx = -1; dx <= 1; dx++) {
                ChunkAccess n = region.getChunk(c.x() + dx, c.z() + dz);
                long mask = 0;
                Heightmap[] hms = new Heightmap[6];
                for (Map.Entry<Heightmap.Types, Heightmap> e : n.getHeightmaps()) {
                    hms[e.getKey().ordinal()] = e.getValue();
                    mask |= 1L << e.getKey().ordinal();
                }
                v.add(mask);
                for (Heightmap h : hms) {
                    if (h == null) continue;
                    for (int k = 0; k < 128; k++) {
                        int i0 = 2 * k, i1 = 2 * k + 1;
                        long a = h.getFirstAvailable(i0 & 15, i0 >> 4), b = h.getFirstAvailable(i1 & 15, i1 >> 4);
                        v.add((a & 0xffffffffL) | (b << 32));
                    }
                }
                v.add(n.getPersistedStatus().isOrAfter(ChunkStatus.TERRAIN) ? 1 : 0);
                for (LevelChunkSection s : n.getSections()) {
                    if (s.hasOnlyAir()) {
                        v.add(0);
                        continue;
                    }
                    if (!encodeSection(table, s.getStates(), v)) return null;
                }
                int k = 0;
                long w = 0;
                for (LevelChunkSection s : n.getSections()) {
                    PalettedContainerRO<Holder<Biome>> b = s.getBiomes();
                    for (int y = 0; y < 4; y++) {
                        for (int z = 0; z < 4; z++) {
                            for (int x = 0; x < 4; x++) {
                                int id = acc.biomeIndex.getInt(b.get(x, y, z));
                                if (id < 0) return null;
                                w |= ((long) id & 0xffff) << (16 * k);
                                if (++k == 4) {
                                    v.add(w);
                                    w = 0;
                                    k = 0;
                                }
                            }
                        }
                    }
                }
                if (k != 0) v.add(w);
                Set<BlockPos> bes = n.getBlockEntitiesPos();
                v.add(bes.size());
                for (BlockPos p : bes) v.add(p.asLong());
                List<SavedTick<Block>> bt = ((ProtoChunkTicks<Block>) n.getBlockTicks()).scheduledTicks();
                v.add(bt.size());
                for (SavedTick<Block> t : bt) {
                    int id = table.idOf(t.type().defaultBlockState());
                    if (id < 0) return null;
                    v.add(t.pos().asLong());
                    v.add(id);
                }
                List<SavedTick<Fluid>> ft = ((ProtoChunkTicks<Fluid>) n.getFluidTicks()).scheduledTicks();
                v.add(ft.size());
                for (SavedTick<Fluid> t : ft) {
                    int code = fluidCode(t.type());
                    if (code < 0) return null;
                    v.add(t.pos().asLong());
                    v.add(code);
                }
                it.unimi.dsi.fastutil.shorts.ShortList[] pp = n.getPostProcessing();
                int total = 0;
                for (var l : pp) total += l == null ? 0 : l.size();
                v.add(total);
                for (int sec = 0; sec < pp.length; sec++) {
                    if (pp[sec] == null) continue;
                    for (int q = 0; q < pp[sec].size(); q++) v.add(((long) sec << 16) | (pp[sec].getShort(q) & 0xffffL));
                }
            }
        }
        return v.toLongArray();
    }

    static int fluidCode(Fluid f) {
        for (int i = 0; i < FLUIDS.length; i++) if (FLUIDS[i] == f) return i;
        return -1;
    }

    private static boolean encodeSection(BlockStateTable table, PalettedContainer<BlockState> states, LongArrayList v) {
        PalettedContainer.Data<BlockState> data = states.data;
        Palette<BlockState> palette = data.palette();
        BitStorage storage = data.storage();
        if (palette instanceof GlobalPalette) {
            v.add(RAW_SECTION);
            for (int i = 0; i < 4096; i += 4) {
                long w = 0;
                for (int j = 0; j < 4; j++) {
                    int idx = i + j;
                    int id = table.idOf(states.get(idx & 15, idx >>> 8, (idx >>> 4) & 15));
                    if (id < 0) return false;
                    w |= ((long) id & 0xffff) << (16 * j);
                }
                v.add(w);
            }
            return true;
        }
        int size = palette.getSize();
        v.add(size);
        for (int i = 0; i < size; i++) {
            int id = table.idOf(palette.valueFor(i));
            if (id < 0) return false;
            v.add(id);
        }
        v.add(storage.getBits());
        long[] raw = storage.getRaw();
        v.add(raw.length);
        v.addElements(v.size(), raw);
        return true;
    }

    @SuppressWarnings("unchecked")
    private static <T> List<List<SavedTick<T>>> tickLists(WorldGenRegion region, ChunkPos c, boolean blocks) {
        List<List<SavedTick<T>>> out = new ArrayList<>(9);
        for (int dz = -1; dz <= 1; dz++) {
            for (int dx = -1; dx <= 1; dx++) {
                ChunkAccess n = region.getChunk(c.x() + dx, c.z() + dz);
                out.add(((ProtoChunkTicks<T>) (blocks ? n.getBlockTicks() : n.getFluidTicks())).scheduledTicks());
            }
        }
        return out;
    }

    /** The decoded native result, validated before anything is applied. */
    static final class Plan {
        long status;
        long[] ops = new long[0];
        BlockState[] states;
        Object[] tickTypes;
        List<long[]> beHeads = new ArrayList<>();
        List<Object> beData = new ArrayList<>();

        static Plan decode(TerrainAccelerator acc, long[] out) {
            Plan p = new Plan();
            if (out == null || out.length < 3 || out[0] != OUT_MAGIC) throw new IllegalStateException("bad magic");
            p.status = out[1];
            if (p.status != 0) return p;
            int i = 3;
            int n = Math.toIntExact(out[i++]);
            if (n < 0 || i + 3L * n > out.length) throw new IllegalStateException("bad op count");
            p.ops = java.util.Arrays.copyOfRange(out, i, i + 3 * n);
            i += 3 * n;
            p.states = new BlockState[n];
            p.tickTypes = new Object[n];
            for (int k = 0; k < n; k++) {
                int kind = (int) (p.ops[3 * k] >>> 32);
                long value = p.ops[3 * k + 2];
                switch (kind) {
                    case OP_BLOCK -> {
                        BlockState s = acc.states.get(value);
                        if (s == null) throw new IllegalStateException("state " + value);
                        p.states[k] = s;
                    }
                    case OP_BLOCK_TICK -> {
                        BlockState s = acc.states.get(value);
                        if (s == null) throw new IllegalStateException("tick block " + value);
                        p.tickTypes[k] = s.getBlock();
                    }
                    case OP_FLUID_TICK -> {
                        if (value < 0 || value >= FLUIDS.length) throw new IllegalStateException("fluid " + value);
                        p.tickTypes[k] = FLUIDS[(int) value];
                    }
                    case OP_SECTION -> {
                        BlockState s = acc.states.get(value);
                        if (s == null) throw new IllegalStateException("state " + value);
                        p.states[k] = s;
                    }
                    case OP_POST_PROCESS -> {}
                    default -> throw new IllegalStateException("op kind " + kind);
                }
            }
            int m = Math.toIntExact(out[i++]);
            for (int k = 0; k < m; k++) {
                long pos = out[i++];
                int kind = (int) out[i++];
                Object data;
                switch (kind) {
                    case BE_REALIZED -> data = null;
                    case BE_LOOT -> {
                        String[] s = new String[1];
                        i = readString(out, i, s);
                        Identifier id = Identifier.tryParse(s[0]);
                        if (id == null) throw new IllegalStateException("loot table " + s[0]);
                        data = new Object[] {ResourceKey.create(Registries.LOOT_TABLE, id), out[i++]};
                    }
                    case BE_SPAWNER -> {
                        String[] s = new String[1];
                        i = readString(out, i, s);
                        Identifier id = Identifier.tryParse(s[0]);
                        Optional<Holder.Reference<EntityType<?>>> type = id == null ? Optional.empty() : BuiltInRegistries.ENTITY_TYPE.get(id);
                        if (type.isEmpty()) throw new IllegalStateException("entity " + s[0]);
                        data = type.get().value();
                    }
                    case BE_BEES -> {
                        int b = Math.toIntExact(out[i++]);
                        int[] ticks = new int[b];
                        for (int j = 0; j < b; j++) ticks[j] = Math.toIntExact(out[i++]);
                        data = ticks;
                    }
                    default -> throw new IllegalStateException("block entity kind " + kind);
                }
                p.beHeads.add(new long[] {pos, kind});
                p.beData.add(data);
            }
            if (i != out.length) throw new IllegalStateException("trailing output");
            return p;
        }

        private static int readString(long[] out, int i, String[] dst) {
            int len = Math.toIntExact(out[i++]);
            if (len < 0 || len > 4096) throw new IllegalStateException("string length " + len);
            byte[] b = new byte[len];
            for (int k = 0; k < len; k++) b[k] = (byte) (out[i + k / 8] >>> (8 * (k % 8)));
            dst[0] = new String(b, StandardCharsets.UTF_8);
            return i + (len + 7) / 8;
        }

        /** Replay through vanilla's region: same writes, same order, same flags. */
        @SuppressWarnings("unchecked")
        void apply(WorldGenRegion region) {
            BlockPos.MutableBlockPos m = new BlockPos.MutableBlockPos();
            for (int k = 0; k < states.length; k++) {
                long head = ops[3 * k];
                int kind = (int) (head >>> 32);
                m.set(BlockPos.getX(ops[3 * k + 1]), BlockPos.getY(ops[3 * k + 1]), BlockPos.getZ(ops[3 * k + 1]));
                switch (kind) {
                    case OP_BLOCK -> region.setBlock(m.immutable(), states[k], (int) head);
                    case OP_BLOCK_TICK -> region.scheduleTick(m.immutable(), (Block) tickTypes[k], 0);
                    case OP_FLUID_TICK -> region.scheduleTick(m.immutable(), (Fluid) tickTypes[k], 0);
                    case OP_SECTION -> {
                        // vanilla OreFeature: BulkSectionAccess, a direct section write (no heightmaps, no block entities)
                        ChunkAccess c = region.getChunk(m);
                        c.getSection(c.getSectionIndex(m.getY())).setBlockState(m.getX() & 15, m.getY() & 15, m.getZ() & 15, states[k], false);
                    }
                    default -> region.getChunk(m).markPosForPostProcessing(m.immutable());
                }
            }
            RandomSource unused = RandomSource.create(0);
            for (int k = 0; k < beHeads.size(); k++) {
                BlockPos pos = BlockPos.of(beHeads.get(k)[0]);
                BlockEntity be = region.getBlockEntity(pos);
                Object data = beData.get(k);
                switch ((int) beHeads.get(k)[1]) {
                    case BE_LOOT -> {
                        Object[] d = (Object[]) data;
                        ResourceKey<net.minecraft.world.level.storage.loot.LootTable> table = (ResourceKey<net.minecraft.world.level.storage.loot.LootTable>) d[0];
                        if (be instanceof RandomizableContainerBlockEntity c) {
                            c.setLootTable(table);
                            c.setLootTableSeed((Long) d[1]);
                        } else if (be instanceof BrushableBlockEntity b) {
                            b.setLootTable(table, (Long) d[1]);
                        }
                    }
                    case BE_SPAWNER -> {
                        if (be instanceof SpawnerBlockEntity s) s.setEntityId((EntityType<?>) data, unused);
                    }
                    case BE_BEES -> {
                        if (be instanceof BeehiveBlockEntity h) {
                            for (int t : (int[]) data) h.storeBee(BeehiveBlockEntity.Occupant.create(t));
                        }
                    }
                    default -> {}
                }
            }
        }

        /** First difference between this plan and what vanilla just did, or null. */
        String compare(TerrainAccelerator acc, WorldGenRegion region, ChunkPos c, LongArrayList rec, List<List<SavedTick<Block>>> tb,
                List<List<SavedTick<Fluid>>> fb) {
            // 1. block writes: same sequence
            int w = 0;
            for (int k = 0; k < states.length; k++) {
                if ((int) (ops[3 * k] >>> 32) != OP_BLOCK) continue;
                if (2 * w + 1 >= rec.size()) return "native wrote more blocks than vanilla (" + (w + 1) + "th write at " + BlockPos.of(ops[3 * k + 1]) + ")";
                long vpos = rec.getLong(2 * w), vsf = rec.getLong(2 * w + 1);
                int vflags = (int) (vsf >>> 32), vstate = (int) vsf;
                long npos = ops[3 * k + 1];
                int nflags = (int) ops[3 * k], nstate = acc.states.idOf(states[k]);
                if (vpos != npos || vflags != nflags || vstate != nstate) {
                    return "write #" + w + ": native " + BlockPos.of(npos) + " " + BlockStateTable.key(states[k]) + " flags " + nflags + ", vanilla " + BlockPos.of(vpos) + " "
                            + (acc.states.get(vstate) == null ? "?" : BlockStateTable.key(acc.states.get(vstate))) + " flags " + vflags;
                }
                w++;
            }
            if (2 * w != rec.size()) return "vanilla wrote more blocks (" + rec.size() / 2 + " vs " + w + ")";
            // 2. scheduled ticks: vanilla's lists = before + native ticks (ProtoChunkTicks keeps the first per position + type)
            String t = compareTicks(region, c, tb, true);
            if (t != null) return t;
            t = compareTicks(region, c, fb, false);
            if (t != null) return t;
            // 3. block-entity data
            for (int k = 0; k < beHeads.size(); k++) {
                BlockPos pos = BlockPos.of(beHeads.get(k)[0]);
                BlockEntity be = region.getChunk(pos).getBlockEntity(pos);
                Object data = beData.get(k);
                switch ((int) beHeads.get(k)[1]) {
                    case BE_LOOT -> {
                        Object[] d = (Object[]) data;
                        ResourceKey<?> table = be instanceof RandomizableContainerBlockEntity rc ? rc.getLootTable() : be instanceof BrushableBlockEntity b ? b.lootTable : null;
                        long seed = be instanceof RandomizableContainerBlockEntity rc ? rc.getLootTableSeed() : be instanceof BrushableBlockEntity b ? b.lootTableSeed : 0;
                        if (!Objects.equals(table, d[0]) || seed != (Long) d[1]) return "loot table at " + pos + ": vanilla " + table + " seed " + seed + ", native " + d[0] + " seed " + d[1];
                    }
                    case BE_SPAWNER -> {
                        if (!(be instanceof SpawnerBlockEntity)) return "spawner missing at " + pos;
                    }
                    case BE_BEES -> {
                        if (!(be instanceof BeehiveBlockEntity h) || h.getOccupantCount() != ((int[]) data).length) return "bees at " + pos;
                    }
                    default -> {
                        if (be == null) return "block entity not realized at " + pos;
                    }
                }
            }
            return null;
        }

        @SuppressWarnings({"unchecked", "rawtypes"})
        private String compareTicks(WorldGenRegion region, ChunkPos c, List before, boolean blocks) {
            int i = 0;
            for (int dz = -1; dz <= 1; dz++) {
                for (int dx = -1; dx <= 1; dx++, i++) {
                    ChunkAccess n = region.getChunk(c.x() + dx, c.z() + dz);
                    List<SavedTick> now = ((ProtoChunkTicks) (blocks ? n.getBlockTicks() : n.getFluidTicks())).scheduledTicks();
                    List<SavedTick> expect = new ArrayList<>((List<SavedTick>) before.get(i));
                    for (int k = 0; k < states.length; k++) {
                        int kind = (int) (ops[3 * k] >>> 32);
                        if (kind != (blocks ? OP_BLOCK_TICK : OP_FLUID_TICK)) continue;
                        BlockPos p = BlockPos.of(ops[3 * k + 1]);
                        if ((p.getX() >> 4) != n.getPos().x() || (p.getZ() >> 4) != n.getPos().z()) continue;
                        Object type = tickTypes[k];
                        boolean dup = false;
                        for (SavedTick s : expect) {
                            if (s.type() == type && s.pos().equals(p)) {
                                dup = true;
                                break;
                            }
                        }
                        if (!dup) expect.add(new SavedTick(type, p, 0, net.minecraft.world.ticks.TickPriority.NORMAL));
                    }
                    if (now.size() != expect.size()) return (blocks ? "block" : "fluid") + " ticks in " + n.getPos() + ": vanilla " + now.size() + ", native " + expect.size();
                    for (int k = 0; k < now.size(); k++) {
                        SavedTick a = now.get(k), b = expect.get(k);
                        if (a.type() != b.type() || !a.pos().equals(b.pos()) || a.priority() != b.priority()) {
                            return (blocks ? "block" : "fluid") + " tick #" + k + " in " + n.getPos() + ": vanilla " + a + ", native " + b;
                        }
                    }
                }
            }
            return null;
        }
    }
}
