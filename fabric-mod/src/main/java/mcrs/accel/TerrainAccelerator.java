package mcrs.accel;

import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.mojang.datafixers.util.Pair;
import com.mojang.serialization.JsonOps;
import it.unimi.dsi.fastutil.objects.Reference2IntOpenHashMap;
import it.unimi.dsi.fastutil.shorts.ShortArrayList;
import it.unimi.dsi.fastutil.shorts.ShortList;
import java.io.ByteArrayOutputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.IdentityHashMap;
import java.util.List;
import java.util.Optional;
import java.util.Random;
import java.util.concurrent.CompletableFuture;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.stream.LongStream;
import net.minecraft.SharedConstants;
import net.minecraft.core.Holder;
import net.minecraft.core.Registry;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.RegistryOps;
import net.minecraft.resources.ResourceKey;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.level.WorldGenRegion;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.StructureManager;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.biome.BiomeGenerationSettings;
import net.minecraft.world.level.biome.BiomeResolver;
import net.minecraft.world.level.biome.BiomeSource;
import net.minecraft.world.level.biome.Climate;
import net.minecraft.world.level.biome.FixedBiomeSource;
import net.minecraft.world.level.biome.MultiNoiseBiomeSource;
import net.minecraft.world.level.biome.TheEndBiomeSource;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.chunk.ChunkAccess;
import net.minecraft.world.level.chunk.GlobalPalette;
import net.minecraft.world.level.chunk.LevelChunkSection;
import net.minecraft.world.level.chunk.PalettedContainer;
import net.minecraft.world.level.chunk.PalettedContainerFactory;
import net.minecraft.world.level.chunk.PalettedContainerRO;
import net.minecraft.world.level.chunk.ProtoChunk;
import net.minecraft.world.level.chunk.Strategy;
import net.minecraft.world.level.chunk.UpgradeData;
import net.minecraft.world.level.levelgen.Beardifier;
import net.minecraft.world.level.levelgen.Heightmap;
import net.minecraft.world.level.levelgen.NoiseBasedChunkGenerator;
import net.minecraft.world.level.levelgen.NoiseGeneratorSettings;
import net.minecraft.world.level.levelgen.NoiseRouter;
import net.minecraft.world.level.levelgen.RandomState;
import net.minecraft.world.level.levelgen.blending.Blender;
import net.minecraft.world.level.levelgen.structure.BoundingBox;
import net.minecraft.world.level.levelgen.structure.pools.JigsawJunction;

/**
 * Native {@code terrain} chunk status for one level: vanilla {@code NoiseBasedChunkGenerator.buildTerrain}
 * (doFill + buildSurface + generateCarvers) computed by {@code mc-worldgen}, fed with what the Java
 * server already stored (region biomes, memoized carver biomes, the vanilla Beardifier), and
 * written back into the {@link ProtoChunk}: block sections, the two worldgen heightmaps and the
 * post-processing marks — everything vanilla's terrain step writes.
 */
public final class TerrainAccelerator {
    static final int INPUT_MAGIC = 0x4d435431;
    static final long OUTPUT_MAGIC = 0x4d434f31L;
    static final long RAW_SECTION = -1;

    public final ServerLevel level;
    public final String dimension;
    public final NoiseBasedChunkGenerator generator;
    public final RandomState randomState;
    final long handle;
    final BlockStateTable states;
    final PalettedContainerFactory factory;
    final Strategy<BlockState> strategy;
    final Reference2IntOpenHashMap<Holder<Biome>> biomeIndex = new Reference2IntOpenHashMap<>();
    final IdentityHashMap<BiomeGenerationSettings, Integer> carverIndex = new IdentityHashMap<>();
    final int minY, height, sections, quarts;
    public final Stats stats = new Stats();
    /** Counters of the native {@code features} step. */
    public final Stats featureStats = new Stats();
    private volatile String featuresDisabled;
    private final AtomicInteger featureVerifyLeft;
    private final java.util.concurrent.atomic.AtomicLong featureCounter = new java.util.concurrent.atomic.AtomicLong();
    /** Counters of the native {@code biomes} step. */
    public final Stats biomeStats = new Stats();
    /** Server biome holder of each native biome index. */
    Holder<Biome>[] biomeHolders;
    private volatile String biomesDisabled;
    private final AtomicInteger biomeVerifyLeft;
    private final java.util.concurrent.atomic.AtomicLong biomeCounter = new java.util.concurrent.atomic.AtomicLong();
    private final AtomicInteger verifyLeft;
    private final java.util.concurrent.atomic.AtomicLong chunkCounter = new java.util.concurrent.atomic.AtomicLong();
    private final int sampleEvery;
    private final boolean verifyAll;
    final boolean disableOnMismatch;
    private final int maxErrors;
    private volatile String disabled;

    private TerrainAccelerator(ServerLevel level, NoiseBasedChunkGenerator generator, long handle, BlockStateTable states, AccelConfig config) {
        this.level = level;
        this.dimension = level.dimension().identifier().toString();
        this.generator = generator;
        this.randomState = level.getChunkSource().randomState();
        this.handle = handle;
        this.states = states;
        this.factory = level.palettedContainerFactory();
        this.strategy = factory.blockStatesStrategy();
        this.minY = level.getMinY();
        this.height = level.getHeight();
        this.sections = height >> 4;
        this.quarts = (height >> 2) * 16;
        this.verifyLeft = new AtomicInteger(Math.max(0, config.verifyChunksPerDimension));
        this.biomeVerifyLeft = new AtomicInteger(Math.max(0, config.verifyChunksPerDimension));
        this.featureVerifyLeft = new AtomicInteger(Math.max(0, config.verifyChunksPerDimension));
        this.verifyAll = config.verifyChunksPerDimension < 0;
        this.sampleEvery = config.sampleEveryChunks;
        this.disableOnMismatch = config.disableOnMismatch;
        this.maxErrors = config.maxNativeErrors;
        biomeIndex.defaultReturnValue(-1);
    }

    public boolean active() {
        return disabled == null;
    }

    public String disabledReason() {
        return disabled;
    }

    public void disable(String reason) {
        if (disabled == null) {
            disabled = reason;
            McrsAccel.LOG.warn("[mcrs-accel] terrain acceleration disabled for {}: {} (vanilla generation continues)", dimension, reason);
        }
    }

    public boolean featuresActive() {
        return featuresDisabled == null;
    }

    public String featuresDisabledReason() {
        return featuresDisabled;
    }

    public void disableFeatures(String reason) {
        if (featuresDisabled == null) {
            featuresDisabled = reason;
            McrsAccel.LOG.warn("[mcrs-accel] feature acceleration disabled for {}: {} (vanilla generation continues)", dimension, reason);
        }
    }

    /** Like {@link #takeVerification()} for the features step. */
    int takeFeatureVerification() {
        if (verifyAll) return VERIFY_INITIAL;
        if (featureVerifyLeft.get() > 0 && featureVerifyLeft.getAndDecrement() > 0) return VERIFY_INITIAL;
        if (sampleEvery > 0 && featureCounter.incrementAndGet() % sampleEvery == 0) return VERIFY_SAMPLE;
        return NO_VERIFY;
    }

    public boolean biomesActive() {
        return biomesDisabled == null;
    }

    public String biomesDisabledReason() {
        return biomesDisabled;
    }

    public void disableBiomes(String reason) {
        if (biomesDisabled == null) {
            biomesDisabled = reason;
            McrsAccel.LOG.warn("[mcrs-accel] biome acceleration disabled for {}: {} (vanilla generation continues)", dimension, reason);
        }
    }

    /** Cheap checks for the biomes step; null = the native path applies to this chunk. */
    String biomePrecheck(ChunkAccess chunk, Blender blender) {
        if (!(chunk instanceof ProtoChunk proto) || chunk.getClass() != ProtoChunk.class) return "not a plain ProtoChunk";
        if (chunk.isUpgrading() || proto.getBelowZeroRetrogen() != null) return "upgrading old chunk";
        if (blender != Blender.empty()) return "blending with old chunks";
        if (chunk.getMinY() != minY || chunk.getHeight() != height) return "chunk height differs from level";
        return null;
    }

    /** Like {@link #takeVerification()} for the biomes step. */
    int takeBiomeVerification() {
        if (verifyAll) return VERIFY_INITIAL;
        if (biomeVerifyLeft.get() > 0 && biomeVerifyLeft.getAndDecrement() > 0) return VERIFY_INITIAL;
        if (sampleEvery > 0 && biomeCounter.incrementAndGet() % sampleEvery == 0) return VERIFY_SAMPLE;
        return NO_VERIFY;
    }

    public int verifyRemaining() {
        return verifyAll ? Integer.MAX_VALUE : Math.max(0, verifyLeft.get());
    }

    void free() {
        NativeBridge.freeGenerator(handle);
    }

    // ------------------------------------------------------------------------------------------
    // construction

    /** Exception carrying a fallback reason (a configuration the native path does not reproduce). */
    static final class Unsupported extends Exception {
        Unsupported(String reason) {
            super(reason, null, false, false);
        }
    }

    /** Build the native generator for {@code level}; throws {@link Unsupported} with the reason. */
    static TerrainAccelerator create(ServerLevel level, byte[] sharedBlob, BlockStateTable states, AccelConfig config, boolean features) throws Unsupported {
        if (!(level.getChunkSource().getGenerator() instanceof NoiseBasedChunkGenerator gen) || gen.getClass() != NoiseBasedChunkGenerator.class) {
            throw new Unsupported("generator " + level.getChunkSource().getGenerator().getClass().getName() + " is not the vanilla noise generator");
        }
        if (SharedConstants.DEBUG_DISABLE_FLUID_GENERATION || SharedConstants.DEBUG_AQUIFERS || SharedConstants.DEBUG_DISABLE_SURFACE
                || SharedConstants.DEBUG_DISABLE_CARVERS || SharedConstants.DEBUG_ONLY_GENERATE_HALF_THE_WORLD) {
            throw new Unsupported("a vanilla worldgen debug flag is set");
        }
        var access = level.registryAccess();
        RegistryOps<JsonElement> ops = RegistryOps.create(JsonOps.INSTANCE, access);
        ByteArrayOutputStream extra = new ByteArrayOutputStream();
        Holder<NoiseGeneratorSettings> settings = gen.generatorSettings();
        String settingsId;
        if (settings.unwrapKey().isPresent()) {
            settingsId = settings.unwrapKey().get().identifier().toString();
        } else {
            JsonElement json = NoiseGeneratorSettings.DIRECT_CODEC.encodeStart(ops, settings.value()).result()
                    .orElseThrow(() -> new Unsupported("inline noise settings cannot be encoded"));
            String path = level.dimension().identifier().getPath().replaceAll("[^a-z0-9_.-]", "_");
            settingsId = "mcrs_runtime:" + path;
            writeEntry(extra, "data/mcrs_runtime/worldgen/noise_settings/" + path + ".json", RegistryExport.exact(json));
        }
        JsonObject stem = new JsonObject();
        stem.addProperty("min_y", level.getMinY());
        stem.addProperty("height", level.getHeight());
        stem.addProperty("has_skylight", level.dimensionType().hasSkyLight());
        stem.addProperty("has_ceiling", level.dimensionType().hasCeiling());
        stem.addProperty("settings", settingsId);
        stem.add("biome_source", biomeSourceJson(gen.getBiomeSource()));

        Registry<Biome> biomes = access.lookupOrThrow(Registries.BIOME);
        String[] javaBiomes = new String[biomes.size()];
        for (int i = 0; i < javaBiomes.length; i++) {
            javaBiomes[i] = biomes.getKey(biomes.byId(i)).toString();
        }
        PalettedContainerFactory factory = level.palettedContainerFactory();
        int[] bits = paletteBits(factory.blockStatesStrategy());
        byte[] blob = sharedBlob;
        if (extra.size() > 0) {
            blob = Arrays.copyOf(sharedBlob, sharedBlob.length + extra.size());
            System.arraycopy(extra.toByteArray(), 0, blob, sharedBlob.length, extra.size());
        }
        long handle;
        String featureProblem = features ? null : "not enabled";
        try {
            if (features) {
                try {
                    handle = NativeBridge.createGenerator(level.dimension().identifier().toString(), level.getSeed(), blob, stem.toString(), javaBiomes, bits, 1);
                } catch (RuntimeException e) {
                    featureProblem = "native generator could not load this dimension's placed features: " + e.getMessage();
                    handle = NativeBridge.createGenerator(level.dimension().identifier().toString(), level.getSeed(), blob, stem.toString(), javaBiomes, bits, 0);
                }
            } else {
                handle = NativeBridge.createGenerator(level.dimension().identifier().toString(), level.getSeed(), blob, stem.toString(), javaBiomes, bits, 0);
            }
        } catch (RuntimeException e) {
            throw new Unsupported("native generator rejected this dimension's worldgen: " + e.getMessage());
        }
        TerrainAccelerator acc = new TerrainAccelerator(level, gen, handle, states, config);
        if (featureProblem != null) acc.featuresDisabled = featureProblem;
        try {
            acc.mapBiomes(biomes);
            acc.selfCheck(gen);
        } catch (Unsupported | RuntimeException e) {
            acc.free();
            throw e instanceof Unsupported u ? u : new Unsupported("self-check failed: " + e);
        }
        return acc;
    }

    private static void writeEntry(ByteArrayOutputStream out, String path, JsonElement json) {
        byte[] p = path.getBytes(StandardCharsets.UTF_8);
        byte[] d = json.toString().getBytes(StandardCharsets.UTF_8);
        for (byte[] b : new byte[][] {p, d}) {
            out.write(b.length & 0xff);
            out.write((b.length >>> 8) & 0xff);
            out.write((b.length >>> 16) & 0xff);
            out.write((b.length >>> 24) & 0xff);
            out.writeBytes(b);
        }
    }

    private static JsonObject biomeSourceJson(BiomeSource source) throws Unsupported {
        JsonObject o = new JsonObject();
        if (source.getClass() == MultiNoiseBiomeSource.class) {
            Climate.ParameterList<Holder<Biome>> list = ((MultiNoiseBiomeSource) source).parameters();
            JsonArray entries = new JsonArray();
            for (Pair<Climate.ParameterPoint, Holder<Biome>> e : list.values()) {
                Climate.ParameterPoint p = e.getFirst();
                JsonArray q = new JsonArray();
                for (Climate.Parameter c : new Climate.Parameter[] {p.temperature(), p.humidity(), p.continentalness(), p.erosion(), p.depth(), p.weirdness()}) {
                    q.add(c.min());
                    q.add(c.max());
                }
                q.add(p.offset());
                JsonObject entry = new JsonObject();
                entry.addProperty("biome", key(e.getSecond()));
                entry.add("parameters", q);
                entries.add(entry);
            }
            o.addProperty("type", "mcrs:multi_noise_quantized");
            o.add("biomes", entries);
        } else if (source.getClass() == TheEndBiomeSource.class) {
            o.addProperty("type", "minecraft:the_end");
        } else if (source.getClass() == FixedBiomeSource.class) {
            o.addProperty("type", "minecraft:fixed");
            o.addProperty("biome", key(((FixedBiomeSource) source).biome));
        } else {
            throw new Unsupported("biome source " + source.getClass().getName() + " is not supported natively");
        }
        return o;
    }

    private static String key(Holder<Biome> h) throws Unsupported {
        Optional<ResourceKey<Biome>> k = h.unwrapKey();
        if (k.isEmpty()) throw new Unsupported("unregistered (inline) biome in the biome source");
        return k.get().identifier().toString();
    }

    /** {@code bits[p]}: stored bits per entry of a block-state container with {@code p} palette entries, -1 = global ids. */
    static int[] paletteBits(Strategy<BlockState> strategy) {
        int[] bits = new int[257];
        bits[0] = -1;
        BlockState probe = net.minecraft.world.level.block.Blocks.AIR.defaultBlockState();
        for (int p = 1; p <= 256; p++) {
            var config = strategy.getConfigurationForPaletteSize(p);
            boolean global = config.createPalette(strategy, List.of(probe)) instanceof GlobalPalette;
            bits[p] = global ? -1 : config.bitsInStorage();
        }
        return bits;
    }

    @SuppressWarnings("deprecation") // vanilla's own generateCarvers uses the same calls
    private void mapBiomes(Registry<Biome> biomes) throws Unsupported {
        String[] names = NativeBridge.biomeNames(handle);
        @SuppressWarnings("unchecked")
        Holder<Biome>[] holders = new Holder[names.length];
        biomeHolders = holders;
        for (int i = 0; i < names.length; i++) {
            Identifier id = Identifier.tryParse(names[i]);
            Optional<Holder.Reference<Biome>> h = id == null ? Optional.empty() : biomes.get(ResourceKey.create(Registries.BIOME, id));
            if (h.isEmpty()) throw new Unsupported("biome " + names[i] + " missing from the server registry");
            biomeIndex.put(h.get(), i);
            holders[i] = h.get();
            // vanilla maps the source chunk's biome to its generation settings (default getter)
            carverIndex.putIfAbsent(generator.getBiomeGenerationSettings(h.get()), i);
        }
    }

    /** Compare uncached biome and density samples with the Java implementation at fixed pseudo-random points. */
    private void selfCheck(NoiseBasedChunkGenerator gen) throws Unsupported {
        Random rnd = new Random(level.getSeed() ^ dimension.hashCode());
        int n = 256;
        int[] q = new int[3 * n];
        int minQ = minY >> 2, hQ = height >> 2;
        for (int i = 0; i < n; i++) {
            q[3 * i] = rnd.nextInt(1 << 16) - (1 << 15);
            q[3 * i + 1] = minQ + rnd.nextInt(hQ);
            q[3 * i + 2] = rnd.nextInt(1 << 16) - (1 << 15);
        }
        int[] rust = NativeBridge.sampleBiomes(handle, q);
        BiomeResolver resolver = gen.getBiomeSource().createUncachedResolver(randomState);
        for (int i = 0; i < n; i++) {
            Holder<Biome> b = resolver.getNoiseBiome(q[3 * i], q[3 * i + 1], q[3 * i + 2]);
            if (biomeIndex.getInt(b) != rust[i]) {
                throw new Unsupported("biome source differs from Java at quart " + q[3 * i] + "," + q[3 * i + 1] + "," + q[3 * i + 2]
                        + " (java " + b.unwrapKey().map(k -> k.identifier().toString()).orElse("?") + ")");
            }
        }
        NoiseRouter router = gen.generatorSettings().value().noiseRouter();
        String[] fields = {"final_density", "temperature", "vegetation", "continents", "erosion", "depth", "ridges", "chunk_surface_level"};
        net.minecraft.world.level.levelgen.densityfunction.DensityFunction[] fns = {router.finalDensity(), router.temperature(), router.vegetation(),
                router.continents(), router.erosion(), router.depth(), router.ridges(), router.chunkSurfaceLevel()};
        int m = 64;
        int[] p = new int[3 * m];
        for (int i = 0; i < m; i++) {
            p[3 * i] = rnd.nextInt(1 << 18) - (1 << 17);
            p[3 * i + 1] = minY + rnd.nextInt(height);
            p[3 * i + 2] = rnd.nextInt(1 << 18) - (1 << 17);
        }
        for (int f = 0; f < fields.length; f++) {
            float[] r = NativeBridge.sampleRouter(handle, fields[f], p);
            for (int i = 0; i < m; i++) {
                float j = randomState.sampleBlockValueUncached(fns[f], p[3 * i], p[3 * i + 1], p[3 * i + 2]);
                if (Float.floatToRawIntBits(j) != Float.floatToRawIntBits(r[i]) && !(Float.isNaN(j) && Float.isNaN(r[i]))) {
                    throw new Unsupported("density " + fields[f] + " differs from Java at " + p[3 * i] + "," + p[3 * i + 1] + "," + p[3 * i + 2]
                            + " (java " + j + ", native " + r[i] + ")");
                }
            }
        }
    }

    // ------------------------------------------------------------------------------------------
    // per chunk

    /** Cheap synchronous checks; null = the native path applies to this chunk. */
    String precheck(ChunkAccess chunk, Blender blender, WorldGenRegion region) {
        if (disabled != null) return "disabled";
        if (!(chunk instanceof ProtoChunk proto) || chunk.getClass() != ProtoChunk.class) return "not a plain ProtoChunk";
        if (chunk.isUpgrading() || proto.getBelowZeroRetrogen() != null) return "upgrading old chunk";
        if (blender != Blender.empty()) return "blending with old chunks";
        if (region == null) return "no carver region";
        if (chunk.getMinY() != minY || chunk.getHeight() != height) return "chunk height differs from level";
        if (SharedConstants.debugVoidTerrain(chunk.getPos())) return "debug void terrain";
        for (LevelChunkSection s : chunk.getSections()) {
            if (!s.hasOnlyAir()) return "chunk already has blocks";
        }
        return null;
    }

    /** The native result for a chunk, decoded and mapped, ready to be committed. */
    final class Prepared {
        final ChunkAccess chunk;
        final PalettedContainer<BlockState>[] containers;
        final int[] worldSurface, oceanFloor;
        final ShortList[] post;
        final long nativeNanos;

        @SuppressWarnings("unchecked")
        Prepared(ChunkAccess chunk, long[] out, long nativeNanos) throws Unsupported {
            this.chunk = chunk;
            this.nativeNanos = nativeNanos;
            int i = 0;
            if (out == null || out.length < 2 || out[i++] != OUTPUT_MAGIC) throw new Unsupported("bad native output");
            if (out[i++] != sections) throw new Unsupported("native section count differs");
            containers = new PalettedContainer[sections];
            for (int s = 0; s < sections; s++) {
                long p = out[i++];
                if (p == RAW_SECTION) {
                    PalettedContainer<BlockState> c = factory.createForBlockStates();
                    for (int k = 0; k < 1024; k++) {
                        long v = out[i++];
                        for (int j = 0; j < 4; j++) {
                            int idx = k * 4 + j;
                            BlockState st = map((v >>> (16 * j)) & 0xffff);
                            c.getAndSetUnchecked(idx & 15, idx >>> 8, (idx >>> 4) & 15, st);
                        }
                    }
                    containers[s] = c;
                    continue;
                }
                if (p < 1 || p > 256) throw new Unsupported("bad palette size " + p);
                List<BlockState> palette = new ArrayList<>((int) p);
                for (int k = 0; k < p; k++) palette.add(map(out[i++]));
                int bits = (int) out[i++];
                int longs = 0;
                if (bits > 0) {
                    int perLong = 64 / bits;
                    longs = (4096 + perLong - 1) / perLong;
                }
                if (p == 1 && palette.get(0).isAir()) {
                    i += longs;
                    continue; // stays the (all-air) section the chunk already has
                }
                Optional<LongStream> data = bits > 0 ? Optional.of(Arrays.stream(out, i, i + longs)) : Optional.empty();
                i += longs;
                var packed = new PalettedContainerRO.PackedData<>(palette, data, bits);
                containers[s] = PalettedContainer.unpack(strategy, packed).getOrThrow(msg -> new IllegalStateException("unpack: " + msg));
            }
            if (out[i] == Long.MIN_VALUE) throw new Unsupported("native terrain did not run");
            worldSurface = new int[256];
            oceanFloor = new int[256];
            for (int k = 0; k < 256; k++) worldSurface[k] = (int) out[i++];
            for (int k = 0; k < 256; k++) oceanFloor[k] = (int) out[i++];
            long n = out[i++];
            if (n < 0 || i + n != out.length) throw new Unsupported("bad post-processing count");
            post = new ShortList[sections];
            for (long k = 0; k < n; k++) {
                long e = out[i++];
                int sec = (int) (e >> 16);
                if (sec < 0 || sec >= sections) throw new Unsupported("bad post-processing section");
                if (post[sec] == null) post[sec] = new ShortArrayList();
                post[sec].add((short) (e & 0xffff));
            }
        }

        private BlockState map(long id) throws Unsupported {
            BlockState s = states.get(id);
            if (s == null) throw new Unsupported("block state " + id + " has no counterpart on this server");
            return s;
        }

        /** Write into the chunk (cannot fail: everything was prepared). */
        void commit() {
            LevelChunkSection[] secs = chunk.getSections();
            for (int s = 0; s < sections; s++) {
                if (containers[s] != null) secs[s] = new LevelChunkSection(containers[s], secs[s].getBiomes());
            }
            Heightmap ws = chunk.getOrCreateHeightmapUnprimed(Heightmap.Types.WORLD_SURFACE_WG);
            Heightmap of = chunk.getOrCreateHeightmapUnprimed(Heightmap.Types.OCEAN_FLOOR_WG);
            for (int z = 0; z < 16; z++) {
                for (int x = 0; x < 16; x++) {
                    ws.setHeight(x, z, worldSurface[x + z * 16]);
                    of.setHeight(x, z, oceanFloor[x + z * 16]);
                }
            }
            for (int s = 0; s < sections; s++) {
                if (post[s] != null) chunk.addPackedPostProcess(post[s], s);
            }
        }

        /** First difference with a chunk generated by vanilla, or null. */
        String compare(ProtoChunk v) {
            LevelChunkSection[] vs = v.getSections();
            LevelChunkSection[] cur = chunk.getSections();
            for (int s = 0; s < sections; s++) {
                for (int idx = 0; idx < 4096; idx++) {
                    int x = idx & 15, y = idx >>> 8, z = (idx >>> 4) & 15;
                    BlockState mine = containers[s] != null ? containers[s].get(x, y, z) : cur[s].getBlockState(x, y, z);
                    BlockState theirs = vs[s].getBlockState(x, y, z);
                    if (mine != theirs) {
                        return "block at " + (chunk.getPos().getMinBlockX() + x) + "," + (minY + s * 16 + y) + "," + (chunk.getPos().getMinBlockZ() + z)
                                + ": native " + BlockStateTable.key(mine) + ", vanilla " + BlockStateTable.key(theirs);
                    }
                }
            }
            Heightmap vws = v.getOrCreateHeightmapUnprimed(Heightmap.Types.WORLD_SURFACE_WG);
            Heightmap vof = v.getOrCreateHeightmapUnprimed(Heightmap.Types.OCEAN_FLOOR_WG);
            for (int z = 0; z < 16; z++) {
                for (int x = 0; x < 16; x++) {
                    if (vws.getFirstAvailable(x, z) != worldSurface[x + z * 16]) return "WORLD_SURFACE_WG at column " + x + "," + z;
                    if (vof.getFirstAvailable(x, z) != oceanFloor[x + z * 16]) return "OCEAN_FLOOR_WG at column " + x + "," + z;
                }
            }
            ShortList[] vp = v.getPostProcessing();
            for (int s = 0; s < sections; s++) {
                ShortList a = post[s], b = vp[s];
                int na = a == null ? 0 : a.size(), nb = b == null ? 0 : b.size();
                if (na != nb || (na > 0 && !a.equals(b))) return "post-processing marks in section " + s + " (" + na + " vs " + nb + ")";
            }
            return null;
        }
    }

    /** Copy what vanilla terrain wrote into a scratch chunk over to {@code chunk}. */
    void adoptVanilla(ChunkAccess chunk, ProtoChunk v) {
        LevelChunkSection[] dst = chunk.getSections();
        LevelChunkSection[] src = v.getSections();
        System.arraycopy(src, 0, dst, 0, sections);
        for (Heightmap.Types t : new Heightmap.Types[] {Heightmap.Types.WORLD_SURFACE_WG, Heightmap.Types.OCEAN_FLOOR_WG}) {
            chunk.getOrCreateHeightmapUnprimed(t).setRawData(chunk, t, v.getOrCreateHeightmapUnprimed(t).getRawData());
        }
        ShortList[] vp = v.getPostProcessing();
        for (int s = 0; s < sections; s++) {
            if (vp[s] != null && !vp[s].isEmpty()) chunk.addPackedPostProcess(vp[s], s);
        }
    }

    /** A fresh chunk with the same position, heights, status and biomes, for a vanilla reference run. */
    ProtoChunk scratchCopy(ChunkAccess chunk) {
        ProtoChunk p = new ProtoChunk(chunk.getPos(), UpgradeData.EMPTY, chunk, factory, null);
        LevelChunkSection[] src = chunk.getSections();
        LevelChunkSection[] dst = p.getSections();
        for (int s = 0; s < sections; s++) {
            dst[s] = new LevelChunkSection(factory.createForBlockStates(), src[s].getBiomes());
        }
        p.setPersistedStatus(chunk.getPersistedStatus());
        return p;
    }

    static final int NO_VERIFY = 0, VERIFY_INITIAL = 1, VERIFY_SAMPLE = 2;

    /** Whether to also run vanilla for this chunk: the first N chunks, every chunk (diagnostics) or a periodic sample. */
    int takeVerification() {
        if (verifyAll) return VERIFY_INITIAL;
        if (verifyLeft.get() > 0 && verifyLeft.getAndDecrement() > 0) return VERIFY_INITIAL;
        if (sampleEvery > 0 && chunkCounter.incrementAndGet() % sampleEvery == 0) return VERIFY_SAMPLE;
        return NO_VERIFY;
    }

    /** Inputs gathered from Java + native call + decode. */
    @SuppressWarnings("deprecation") // carverBiome: vanilla generateCarvers memoizes through it too
    Prepared prepare(ChunkAccess chunk, WorldGenRegion region, StructureManager structureManager) throws Unsupported {
        ChunkPos pos = chunk.getPos();
        int[] beard = beardifier(Beardifier.forStructuresInChunk(structureManager, pos));
        if (beard.length > 1) stats.beardified.increment();
        int[] in = new int[5 + 9 * quarts + 289 + beard.length];
        int k = 0;
        in[k++] = INPUT_MAGIC;
        in[k++] = pos.x();
        in[k++] = pos.z();
        in[k++] = 0;
        in[k++] = quarts;
        for (int i = 0; i < 9; i++) {
            int dx = i % 3 - 1, dz = i / 3 - 1;
            ChunkAccess c = dx == 0 && dz == 0 ? chunk : region.getChunk(pos.x() + dx, pos.z() + dz);
            LevelChunkSection[] secs = c.getSections();
            if (secs.length != sections) throw new Unsupported("neighbour chunk height differs");
            Holder<Biome> last = null;
            int lastIdx = -1;
            for (LevelChunkSection sec : secs) {
                PalettedContainerRO<Holder<Biome>> b = sec.getBiomes();
                for (int y = 0; y < 4; y++) {
                    for (int z = 0; z < 4; z++) {
                        for (int x = 0; x < 4; x++) {
                            Holder<Biome> h = b.get(x, y, z);
                            if (h != last) {
                                last = h;
                                lastIdx = biomeIndex.getInt(h);
                                if (lastIdx < 0) throw new Unsupported("biome unknown to the native generator");
                            }
                            in[k++] = lastIdx;
                        }
                    }
                }
            }
        }
        // vanilla generateCarvers: chunk.carverBiome(() -> getBiomeGenerationSettingsForCarver(uncachedResolver, sourcePos))
        BiomeResolver resolver = generator.getBiomeSource().createUncachedResolver(randomState);
        for (int dx = -8; dx <= 8; dx++) {
            for (int dz = -8; dz <= 8; dz++) {
                ChunkPos source = new ChunkPos(pos.x() + dx, pos.z() + dz);
                ChunkAccess c = region.getChunk(source.x(), source.z());
                BiomeGenerationSettings s = c.carverBiome(() -> generator.getBiomeGenerationSettingsForCarver(resolver, source));
                Integer idx = carverIndex.get(s);
                if (idx == null) throw new Unsupported("carver biome settings unknown to the native generator");
                in[k++] = idx;
            }
        }
        System.arraycopy(beard, 0, in, k, beard.length);
        long t0 = System.nanoTime();
        long[] out;
        try {
            out = NativeBridge.buildTerrain(handle, in);
        } catch (RuntimeException e) {
            stats.nativeErrors.increment();
            if (stats.nativeErrors.sum() >= maxErrors) disable(maxErrors + " native errors, last: " + e.getMessage());
            McrsAccel.LOG.warn("[mcrs-accel] native terrain failed for {} {} ({}); using vanilla for this chunk", dimension, pos, e.getMessage());
            throw new Unsupported("native error");
        }
        return new Prepared(chunk, out, System.nanoTime() - t0);
    }

    private static int[] beardifier(Beardifier b) throws Unsupported {
        if (b == Beardifier.EMPTY || b.affectedBox == null) return new int[] {0};
        List<Beardifier.Rigid> rigids = b.pieces;
        List<JigsawJunction> junctions = b.junctions;
        int[] v = new int[1 + 6 + 1 + 8 * rigids.size() + 1 + 3 * junctions.size()];
        int k = 0;
        v[k++] = 1;
        BoundingBox a = b.affectedBox;
        v[k++] = a.minX();
        v[k++] = a.minY();
        v[k++] = a.minZ();
        v[k++] = a.maxX();
        v[k++] = a.maxY();
        v[k++] = a.maxZ();
        v[k++] = rigids.size();
        for (Beardifier.Rigid r : rigids) {
            BoundingBox bb = r.box();
            v[k++] = bb.minX();
            v[k++] = bb.minY();
            v[k++] = bb.minZ();
            v[k++] = bb.maxX();
            v[k++] = bb.maxY();
            v[k++] = bb.maxZ();
            v[k++] = switch (r.terrainAdjustment().name()) {
                case "NONE" -> 0;
                case "BURY" -> 1;
                case "BEARD_THIN" -> 2;
                case "BEARD_BOX" -> 3;
                case "ENCAPSULATE" -> 4;
                default -> throw new Unsupported("terrain adjustment " + r.terrainAdjustment() + " is not vanilla");
            };
            v[k++] = r.groundLevelDelta();
        }
        v[k++] = junctions.size();
        for (JigsawJunction j : junctions) {
            v[k++] = j.getSourceX();
            v[k++] = j.getSourceGroundY();
            v[k++] = j.getSourceZ();
        }
        return v;
    }

    /** Completed future of {@code chunk} (helper for the hook). */
    static CompletableFuture<ChunkAccess> done(ChunkAccess chunk) {
        return CompletableFuture.completedFuture(chunk);
    }
}
