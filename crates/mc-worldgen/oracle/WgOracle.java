import java.io.*;
import java.lang.reflect.*;
import java.nio.*;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.*;
import java.util.stream.*;

import net.minecraft.SharedConstants;
import net.minecraft.core.*;
import net.minecraft.core.registries.Registries;
import net.minecraft.nbt.*;
import net.minecraft.resources.*;
import net.minecraft.server.*;
import net.minecraft.server.dedicated.*;
import net.minecraft.server.packs.repository.*;
import net.minecraft.util.*;
import net.minecraft.world.level.*;
import net.minecraft.world.level.biome.*;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.chunk.*;
import net.minecraft.world.level.dimension.*;
import net.minecraft.world.level.levelgen.*;
import net.minecraft.world.level.levelgen.blending.Blender;
import net.minecraft.world.level.levelgen.densityfunction.*;
import net.minecraft.world.level.levelgen.material.rule.MaterialRule;
import net.minecraft.world.level.levelgen.synth.*;
import net.minecraft.world.level.storage.*;

/** Worldgen oracle for mcrs differential tests (development only). */
public class WgOracle {
    static PrintStream out = System.out;

    public static void main(String[] a) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        try {
            switch (a[0]) {
                case "vectors" -> vectors();
                case "paramlist" -> paramlist();
                case "blockclasses" -> blockClasses();
                case "baseheight" -> baseheight(a[1], Long.parseLong(a[2]));
                case "density" -> density(a[1], Long.parseLong(a[2]), Path.of(a[3]));
                case "chunks" -> chunks(a[1], Long.parseLong(a[2]), Integer.parseInt(a[3]), Integer.parseInt(a[4]),
                        Integer.parseInt(a[5]), Integer.parseInt(a[6]), Path.of(a[7]), a.length > 8 ? a[8] : "");
                default -> throw new IllegalArgumentException("unknown command " + a[0]);
            }
        } catch (Throwable t) {
            t.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    // ---------------------------------------------------------------- vectors
    static void p(String k, Object v) { out.println(k + " " + v); }
    static String fb(float f) { return Integer.toString(Float.floatToRawIntBits(f)); }
    static String db(double d) { return Long.toString(Double.doubleToRawLongBits(d)); }

    static void vectors() {
        LegacyRandomSource lr = new LegacyRandomSource(42L);
        p("legacy42.nextInt", lr.nextInt());
        p("legacy42.nextInt10", lr.nextInt(10));
        p("legacy42.nextInt100", lr.nextInt(100));
        p("legacy42.nextInt64", lr.nextInt(64));
        p("legacy42.nextLong", lr.nextLong());
        p("legacy42.nextDouble", db(lr.nextDouble()));
        p("legacy42.nextFloat", fb(lr.nextFloat()));
        p("legacy42.nextGaussian", db(lr.nextGaussian()));
        p("legacy42.nextBoolean", lr.nextBoolean());
        XoroshiroRandomSource xr = new XoroshiroRandomSource(12345L);
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < 8; i++) sb.append(xr.nextLong()).append(',');
        p("xoro12345.nextLong8", sb);
        p("xoro12345.nextInt7", xr.nextInt(7));
        p("xoro12345.nextInt1000", xr.nextInt(1000));
        p("xoro12345.nextInt256", xr.nextInt(256));
        p("xoro12345.nextInt", xr.nextInt());
        p("xoro12345.nextDouble", db(xr.nextDouble()));
        p("xoro12345.nextFloat", fb(xr.nextFloat()));
        p("xoro12345.nextGaussian", db(xr.nextGaussian()));
        RandomSupport.Seed128bit s = RandomSupport.seedFromHashOf("minecraft:temperature");
        p("md5.temperature", s.seedLo() + "," + s.seedHi());
        s = RandomSupport.seedFromHashOf("octave_-10");
        p("md5.octave-10", s.seedLo() + "," + s.seedHi());
        p("mix.12345", RandomSupport.mixStafford13(12345L));
        PositionalRandomFactory pf = new XoroshiroRandomSource(-4172144997902289642L).forkPositional();
        p("pos.at", pf.at(100, -20, -300).nextLong());
        p("pos.fromHash", pf.fromHashOf("minecraft:aquifer").nextLong());
        PositionalRandomFactory lpf = new LegacyRandomSource(777L).forkPositional();
        p("lpos.at", lpf.at(-5, 70, 9).nextLong());
        p("lpos.fromHash", lpf.fromHashOf("minecraft:aquifer").nextLong());
        p("getSeed", Mth.getSeed(12, -64, -77777));
        p("obfuscate.0", BiomeManager.obfuscateSeed(0L));
        p("obfuscate.12345", BiomeManager.obfuscateSeed(12345L));
        p("obfuscate.-1", BiomeManager.obfuscateSeed(-1L));
        p("dsum", db(DoubleStream.of(1.5 * 0.1, 0.3, 1e-17, 0.7, 1.1).sum()));
        p("dsum2", db(DoubleStream.of(0.3333333333333333, 0.16666666666666666, 0.08333333333333333).sum()));
        p("round", Math.round(-2.5f) + "," + Math.round(2.5f) + "," + Math.round(0.49999997f));
        // Perlin / smeared / simplex
        PerlinNoise pn = new PerlinNoise(new XoroshiroRandomSource(1L));
        double[][] pts = {{0, 0, 0}, {1.5, -2.25, 3.75}, {-123.456, 78.9, 1000.125}, {1e7, -3e7, 5.5}, {0.5, 64, -0.5}};
        for (int i = 0; i < pts.length; i++) {
            p("perlin.get." + i, fb(pn.get(pts[i][0], pts[i][1], pts[i][2])));
            p("perlin.get2." + i, fb(pn.get(pts[i][0], pts[i][2])));
        }
        SmearedPerlinNoise sp = new SmearedPerlinNoise(new XoroshiroRandomSource(2L), 3.7);
        for (int i = 0; i < pts.length; i++) p("smeared.get." + i, fb(sp.get(pts[i][0], pts[i][1], pts[i][2])));
        SimplexNoise sn = new SimplexNoise(new LegacyRandomSource(3L));
        for (int i = 0; i < pts.length; i++) {
            p("simplex.get." + i, fb(sn.get(pts[i][0], pts[i][1], pts[i][2])));
            p("simplex.get2." + i, fb(sn.get(pts[i][0], pts[i][2])));
        }
        DensityVolume vol = new DensityVolume(3, 5, 2, -7, -64, 1000, 4, 8, 4);
        DensityBuffer buf = DensityBuffer.createUnpooled(vol.size());
        pn.addToVolume(buf, vol, 0.37, 0.66, 1.5f);
        p("perlin.vol", floats(buf, vol.size()));
        buf = DensityBuffer.createUnpooled(vol.size());
        sp.addToVolume(buf, vol, 0.37, 0.66, 1.5f);
        p("smeared.vol", floats(buf, vol.size()));
        buf = DensityBuffer.createUnpooled(vol.size());
        sn.addToVolume(buf, vol, 0.37, 0.66, 1.5f);
        p("simplex.vol", floats(buf, vol.size()));
        // NormalNoise equal to worldgen/noise/temperature.json
        NormalNoise.Builder b = NormalNoise.builder();
        b.setBaseOctave(-10); b.setOctaveCount(6); b.setBaseAmplitude(1.2453007926713473);
        b.setAmplitudeModifier(0, 1.5); b.setAmplitudeModifier(1, 0.0); b.setAmplitudeModifier(2, 1.0);
        b.setAmplitudeModifier(3, 0.0); b.setAmplitudeModifier(4, 0.0); b.setAmplitudeModifier(5, 0.0);
        NormalNoise nn = b.build();
        p("normal.range", fb(nn.range().max()));
        Noise n = nn.create(new XoroshiroRandomSource(99L));
        for (int i = 0; i < pts.length; i++) p("normal.get." + i, fb(n.get(pts[i][0], pts[i][1], pts[i][2])));
        buf = DensityBuffer.createUnpooled(vol.size());
        n.addToVolume(buf, vol, 0.37, 0.66, 1.0f);
        p("normal.vol", floats(buf, vol.size()));
        NormalNoise.Builder lb = NormalNoise.builder();
        lb.setBaseOctave(-7); lb.setOctaveCount(2); lb.setBaseAmplitude(0.9494731054427981);
        Noise ln = lb.build().createForLegacyNetherBiome(new LegacyRandomSource(5L));
        for (int i = 0; i < pts.length; i++) p("legacynether.get." + i, fb(ln.get(pts[i][0], pts[i][1], pts[i][2])));
    }

    static void baseheight(String dim, long seed) throws Exception {
        loadRegistries();
        LevelStem s = stem(dim);
        DimensionType type = s.type().value();
        NoiseBasedChunkGenerator gen = (NoiseBasedChunkGenerator) s.generator();
        RandomState rs = RandomState.create(registries.lookupOrThrow(Registries.NOISE), seed, gen.generatorSettings().value());
        LevelHeightAccessor height = LevelHeightAccessor.create(type.minY(), type.height());
        XoroshiroRandomSource r = new XoroshiroRandomSource(seed);
        for (int i = 0; i < 300; i++) {
            int x = r.nextInt(20000) - 10000, z = r.nextInt(20000) - 10000;
            out.println(x + " " + z + " " + gen.getBaseHeight(x, z, Heightmap.Types.WORLD_SURFACE_WG, height, rs) + " "
                    + gen.getBaseHeight(x, z, Heightmap.Types.OCEAN_FLOOR_WG, height, rs));
        }
    }

    static void paramlist() {
        var presets = MultiNoiseBiomeSourceParameterList.knownPresets();
        for (var e : presets.entrySet()) {
            for (var pair : e.getValue().values()) {
                Climate.ParameterPoint pt = pair.getFirst();
                StringBuilder sb = new StringBuilder(e.getKey().id().toString());
                for (Climate.Parameter q : new Climate.Parameter[]{pt.temperature(), pt.humidity(), pt.continentalness(), pt.erosion(), pt.depth(), pt.weirdness()})
                    sb.append(' ').append(q.min()).append(' ').append(q.max());
                sb.append(' ').append(pt.offset()).append(' ').append(pair.getSecond().identifier());
                out.println(sb);
            }
        }
    }

    static String floats(DensityBuffer b, int n) {
        StringBuilder sb = new StringBuilder();
        for (int i = 0; i < n; i++) sb.append(fb(b.get(i))).append(',');
        return sb.toString();
    }


    // ---------------------------------------------------------------- block behaviour classes
    /** name, class chain up to Block, and the private TagKey/Block fields of the instance. */
    static void blockClasses() throws Exception {
        Field ignite = net.minecraft.world.level.block.FireBlock.class.getDeclaredField("igniteOdds");
        ignite.setAccessible(true);
        @SuppressWarnings("unchecked")
        var igniteOdds = (it.unimi.dsi.fastutil.objects.Object2IntMap<Block>) ignite.get(net.minecraft.world.level.block.Blocks.FIRE);
        for (Block b : net.minecraft.core.registries.BuiltInRegistries.BLOCK) {
            StringBuilder sb = new StringBuilder(net.minecraft.core.registries.BuiltInRegistries.BLOCK.getKey(b).toString());
            for (Class<?> c = b.getClass(); c != null && c != Object.class; c = c.getSuperclass()) {
                sb.append(' ').append(c.getSimpleName().isEmpty() ? c.getName() : c.getSimpleName());
                if (c == Block.class) break;
            }
            for (Class<?> c = b.getClass(); c != null && c != Block.class; c = c.getSuperclass()) {
                for (Field f : c.getDeclaredFields()) {
                    if (java.lang.reflect.Modifier.isStatic(f.getModifiers())) continue;
                    f.setAccessible(true);
                    Object v = f.get(b);
                    if (v instanceof net.minecraft.tags.TagKey<?> t) sb.append(" @").append(f.getName()).append('=').append('#').append(t.location());
                    else if (v instanceof Block ob) sb.append(" @").append(f.getName()).append('=').append(net.minecraft.core.registries.BuiltInRegistries.BLOCK.getKey(ob));
                }
            }
            if (igniteOdds.getInt(b) > 0) sb.append(" @ignite=").append(igniteOdds.getInt(b));
            out.println(sb);
        }
    }

    // ---------------------------------------------------------------- world bootstrap
    static Object invokeMain(String name, Object... args) throws Exception {
        Method m = Arrays.stream(Main.class.getDeclaredMethods()).filter(x -> x.getName().equals(name)).findFirst().orElseThrow();
        m.setAccessible(true);
        return m.invoke(null, args);
    }

    static RegistryAccess registries;

    static void loadRegistries() throws Exception {
        Path work = Files.createTempDirectory(Path.of("."), "session.");
        Properties props = new Properties();
        props.setProperty("online-mode", "false");
        props.setProperty("server-port", "25621");
        props.setProperty("level-seed", "0");
        props.setProperty("management-server-enabled", "false");
        try (var w = Files.newOutputStream(work.resolve("server.properties"))) { props.store(w, "WgOracle"); }
        var settings = new DedicatedServerSettings(work.resolve("server.properties"));
        var access = LevelStorageSource.createDefault(work).validateAndCreateAccess("world");
        var packs = ServerPacksSource.createPackRepository(access);
        var config = (WorldLoader.InitConfig) invokeMain("loadOrCreateConfig", settings.getProperties(), null, false, packs);
        WorldStem stem = WorldLoader.load(config, ctx -> {
            try {
                @SuppressWarnings("unchecked")
                var r = (WorldLoader.DataLoadOutput<LevelDataAndDimensions.WorldDataAndGenSettings>) invokeMain("createNewWorldData", settings, ctx,
                        ctx.datapackDimensions().lookupOrThrow(Registries.LEVEL_STEM), false, false);
                return r;
            } catch (Exception e) { throw new RuntimeException(e); }
        }, WorldStem::new, ForkJoinPool.commonPool(), Runnable::run).get();
        registries = stem.registries().compositeAccess();
    }

    static LevelStem stem(String dim) {
        LevelStem s = registries.lookupOrThrow(Registries.LEVEL_STEM).getValue(Identifier.parse(dim));
        if (s == null) throw new IllegalArgumentException("unknown dimension " + dim);
        return s;
    }

    // ---------------------------------------------------------------- density dumps (uncached)
    static void writeFloats(DataOutputStream o, float[] v) throws IOException {
        ByteBuffer bb = ByteBuffer.allocate(v.length * 4).order(ByteOrder.LITTLE_ENDIAN);
        for (float f : v) bb.putFloat(f);
        o.writeInt(Integer.reverseBytes(v.length));
        o.write(bb.array());
    }

    static void density(String dim, long seed, Path outFile) throws Exception {
        loadRegistries();
        LevelStem s = stem(dim);
        NoiseBasedChunkGenerator gen = (NoiseBasedChunkGenerator) s.generator();
        NoiseGeneratorSettings settings = gen.generatorSettings().value();
        RandomState rs = RandomState.create(registries.lookupOrThrow(Registries.NOISE), seed, settings);
        NoiseRouter r = settings.noiseRouter();
        Map<String, DensityFunction> fns = new LinkedHashMap<>();
        fns.put("temperature", r.temperature());
        fns.put("vegetation", r.vegetation());
        fns.put("continents", r.continents());
        fns.put("erosion", r.erosion());
        fns.put("depth", r.depth());
        fns.put("ridges", r.ridges());
        fns.put("chunk_surface_level", r.chunkSurfaceLevel());
        fns.put("final_density", r.finalDensity());
        settings.aquifers().ifPresent(aq -> {
            fns.put("aquifer.barrier", aq.barrierNoise());
            fns.put("aquifer.floodedness", aq.fluidLevelFloodednessNoise());
            fns.put("aquifer.spread", aq.fluidLevelSpreadNoise());
            fns.put("aquifer.lava", aq.lavaNoise());
            fns.put("aquifer.exclusion", aq.exclusion());
            fns.put("aquifer.surface_level", aq.surfaceLevel());
        });
        int[][] pts = {{0, 0, 0}, {5, 64, -9}, {-100, -50, 300}, {1234, 120, -5678}, {-3, 200, 7}, {17, -63, 33}, {100000, 30, -250000}, {-1, 70, -1}};
        int minY = settings.noiseSettings().minY(), h = settings.noiseSettings().height();
        DensityVolume[] vols = {
                new DensityVolume(16, h, 16, 32, minY, -48),
                new DensityVolume(4, h / 4, 4, -64, minY, 16, 4, 4, 4),
                new DensityVolume(5, 3, 6, -13, 37, 21),
                new DensityVolume(2, 2, 2, 8, 0, 4, 4, 8, 4),
        };
        try (var o = new DataOutputStream(new BufferedOutputStream(Files.newOutputStream(outFile)))) {
            for (var e : fns.entrySet()) {
                o.writeUTF(e.getKey());
                float[] pv = new float[pts.length];
                for (int i = 0; i < pts.length; i++) pv[i] = rs.sampleBlockValueUncached(e.getValue(), pts[i][0], pts[i][1], pts[i][2]);
                writeFloats(o, pv);
                for (DensityVolume v : vols) {
                    DensityBuffer b = DensityBuffer.createUnpooled(v.size());
                    rs.getSampler(e.getValue()).sampleVolume(SamplerContext.EMPTY_UNCACHED, b, v);
                    float[] fv = new float[v.size()];
                    for (int i = 0; i < fv.length; i++) fv[i] = b.get(i);
                    writeFloats(o, fv);
                }
            }
        }
        out.println("ok " + fns.size());
    }

    // ---------------------------------------------------------------- chunk dumps (noise + surface, no carvers)
    static Method method(Class<?> c, String name) {
        for (Method m : c.getDeclaredMethods()) if (m.getName().equals(name)) { m.setAccessible(true); return m; }
        throw new IllegalArgumentException("no method " + name);
    }

    static void chunks(String dim, long seed, int x0, int z0, int x1, int z1, Path outDir, String mode) throws Exception {
        loadRegistries();
        Files.createDirectories(outDir);
        LevelStem s = stem(dim);
        DimensionType type = s.type().value();
        NoiseBasedChunkGenerator gen = (NoiseBasedChunkGenerator) s.generator();
        NoiseGeneratorSettings settings = gen.generatorSettings().value();
        RandomState rs = RandomState.create(registries.lookupOrThrow(Registries.NOISE), seed, settings);
        LevelHeightAccessor height = LevelHeightAccessor.create(type.minY(), type.height());
        PalettedContainerFactory pcf = PalettedContainerFactory.create(registries);
        Method doCreateBiomes = method(ChunkGenerator.class, "doCreateBiomes");
        Method doFill = method(NoiseBasedChunkGenerator.class, "doFill");
        Method buildSurface = method(NoiseBasedChunkGenerator.class, "buildSurface");
        Method generateCarvers = method(NoiseBasedChunkGenerator.class, "generateCarvers");
        Aquifer.FluidPicker picker = (Aquifer.FluidPicker) method(NoiseBasedChunkGenerator.class, "createFluidPicker").invoke(null, settings);
        long zoomSeed = BiomeManager.obfuscateSeed(seed);
        boolean biomesOnly = mode.equals("biomes");
        boolean noSurface = mode.equals("noise");
        boolean carvers = mode.equals("carvers");
        // 1) biomes for the range expanded by one chunk, z-major then x, on this thread
        long tBiomes = System.nanoTime();
        Map<Long, ProtoChunk> chunkMap = new HashMap<>();
        int e = biomesOnly ? 0 : 1;
        for (int z = z0 - e; z <= z1 + e; z++)
            for (int x = x0 - e; x <= x1 + e; x++) {
                ProtoChunk c = new ProtoChunk(new ChunkPos(x, z), UpgradeData.EMPTY, height, pcf, null);
                doCreateBiomes.invoke(gen, Blender.empty(), rs, c);
                c.setPersistedStatus(net.minecraft.world.level.chunk.status.ChunkStatus.BIOMES);
                chunkMap.put(ChunkPos.pack(x, z), c);
            }
        tBiomes = System.nanoTime() - tBiomes;
        long tTerrain = 0, tDump = 0;
        BiomeResolver regionBiomes = (qx, qy, qz) -> {
            ProtoChunk c = chunkMap.get(ChunkPos.pack(QuartPos.toSection(qx), QuartPos.toSection(qz)));
            if (c == null) throw new IllegalStateException("biome lookup outside region " + qx + "," + qz);
            return c.getNoiseBiome(qx, qy, qz);
        };
        BiomeManager bm = new BiomeManager(regionBiomes, zoomSeed);
        MaterialRule rule = settings.materialRule().value();
        for (int z = z0; z <= z1; z++)
            for (int x = x0; x <= x1; x++) {
                ProtoChunk c = chunkMap.get(ChunkPos.pack(x, z));
                long t0 = System.nanoTime();
                if (!biomesOnly) {
                    NoiseSettings ns = settings.noiseSettings().clampToHeightAccessor(c.getHeightAccessorForGeneration());
                    DensityVolume vol = new DensityVolume(16, ns.height(), 16, c.getPos().getMinBlockX(), ns.minY(), c.getPos().getMinBlockZ());
                    try (NoiseChunk nc = new NoiseChunk(rs, Beardifier.EMPTY, settings, picker, Blender.empty(), vol)) {
                        doFill.invoke(gen, nc, c);
                        if (!noSurface) {
                            Set<Holder<Biome>> possible = new HashSet<>();
                            for (int dz = -1; dz <= 1; dz++)
                                for (int dx = -1; dx <= 1; dx++) chunkMap.get(ChunkPos.pack(x + dx, z + dz)).collectBiomesInPalette(possible);
                            buildSurface.invoke(gen, c, nc, rs, bm, possible, rule);
                            if (carvers) {
                                // vanilla buildTerrain: carvers last (null region = uncached carver biomes, same result),
                                // then ChunkStatusTasks.buildTerrain primes the final heightmaps.
                                generateCarvers.invoke(gen, c, Blender.empty(), nc, rs, bm, null, rule);
                                Heightmap.primeHeightmaps(c, EnumSet.of(Heightmap.Types.MOTION_BLOCKING, Heightmap.Types.MOTION_BLOCKING_NO_LEAVES, Heightmap.Types.OCEAN_FLOOR, Heightmap.Types.WORLD_SURFACE));
                            }
                        }
                    }
                }
                tTerrain += System.nanoTime() - t0;
                dump(c, x, z, outDir, biomesOnly ? "biomes" : noSurface ? "mcrs:noise" : carvers ? "terrain" : "mcrs:noise_surface");
            }
        System.err.printf("timing: biomes %.1f ms total (%d chunks), terrain %.2f ms/chunk%n", tBiomes / 1e6, chunkMap.size(), tTerrain / 1e6 / ((x1 - x0 + 1) * (z1 - z0 + 1)));
        out.println("ok");
    }

    static void dump(ChunkAccess chunk, int x, int z, Path outDir, String status) throws IOException {
        var root = new CompoundTag();
        root.putInt("DataVersion", SharedConstants.getCurrentVersion().dataVersion().version());
        root.putString("Status", status);
        root.putInt("xPos", x);
        root.putInt("zPos", z);
        var names = new ArrayList<String>();
        var sections = new ListTag();
        int index = 0;
        for (var section : chunk.getSections()) {
            var tag = new CompoundTag();
            tag.putByte("Y", (byte) (chunk.getMinSectionY() + index++));
            int[] blocks = new int[4096], biomes = new int[64];
            for (int y = 0; y < 16; y++) for (int zz = 0; zz < 16; zz++) for (int xx = 0; xx < 16; xx++)
                blocks[(y * 16 + zz) * 16 + xx] = Block.getId(section.getBlockState(xx, y, zz));
            for (int y = 0; y < 4; y++) for (int zz = 0; zz < 4; zz++) for (int xx = 0; xx < 4; xx++) {
                String name = section.getNoiseBiome(xx, y, zz).unwrapKey().orElseThrow().identifier().toString();
                int id = names.indexOf(name);
                if (id < 0) { id = names.size(); names.add(name); }
                biomes[(y * 4 + zz) * 4 + xx] = id;
            }
            tag.putIntArray("block_states", blocks);
            tag.putIntArray("biomes", biomes);
            sections.add(tag);
        }
        root.put("sections", sections);
        var biomeNames = new ListTag();
        for (String n : names) biomeNames.add(StringTag.valueOf(n));
        root.put("biome_names", biomeNames);
        var maps = new CompoundTag();
        for (var e : chunk.getHeightmaps()) {
            int[] values = new int[256];
            for (int zz = 0; zz < 16; zz++) for (int xx = 0; xx < 16; xx++) values[zz * 16 + xx] = e.getValue().getFirstAvailable(xx, zz);
            maps.putIntArray(e.getKey().getSerializationKey(), values);
        }
        root.put("heightmaps", maps);
        try (var stream = new DataOutputStream(new BufferedOutputStream(Files.newOutputStream(outDir.resolve("c." + x + "." + z + ".nbt"))))) {
            NbtIo.write(root, stream);
        }
    }
}
