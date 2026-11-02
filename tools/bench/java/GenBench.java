import java.io.*;
import java.lang.reflect.*;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.*;
import java.util.concurrent.atomic.*;

import net.minecraft.SharedConstants;
import net.minecraft.core.*;
import net.minecraft.core.registries.Registries;
import net.minecraft.nbt.*;
import net.minecraft.resources.*;
import net.minecraft.server.*;
import net.minecraft.server.dedicated.*;
import net.minecraft.server.packs.repository.*;
import net.minecraft.world.level.*;
import net.minecraft.world.level.biome.*;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.chunk.*;
import net.minecraft.world.level.dimension.*;
import net.minecraft.world.level.levelgen.*;
import net.minecraft.world.level.levelgen.blending.Blender;
import net.minecraft.world.level.levelgen.densityfunction.*;
import net.minecraft.world.level.levelgen.material.rule.MaterialRule;
import net.minecraft.world.level.storage.*;

/**
 * mcrs-bench: stage-equivalent vanilla generation kernel (development/benchmark tool only).
 * Runs the vanilla 26.3 code for the stages mcrs implements — biomes (doCreateBiomes), noise +
 * aquifers + ore veins (NoiseBasedChunkGenerator.doFill) and surface rules (buildSurface) — on a
 * fixed thread pool, without carvers, structures, features, lighting, the chunk scheduler or I/O.
 *
 *   GenBench bench <dim> <seed> <threads> <chunks> <reps> <warmupReps>
 *   GenBench dump  <dim> <seed> <x0> <z0> <x1> <z1> <outDir>
 */
public class GenBench {
    static RegistryAccess registries;

    public static void main(String[] a) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        try {
            loadRegistries();
            switch (a[0]) {
                case "bench" -> bench(a[1], Long.parseLong(a[2]), Integer.parseInt(a[3]), Integer.parseInt(a[4]),
                        Integer.parseInt(a[5]), Integer.parseInt(a[6]));
                case "dump" -> dump(a[1], Long.parseLong(a[2]), Integer.parseInt(a[3]), Integer.parseInt(a[4]),
                        Integer.parseInt(a[5]), Integer.parseInt(a[6]), Path.of(a[7]));
                default -> throw new IllegalArgumentException("unknown command " + a[0]);
            }
        } catch (Throwable t) {
            t.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    static Object invokeMain(String name, Object... args) throws Exception {
        Method m = Arrays.stream(Main.class.getDeclaredMethods()).filter(x -> x.getName().equals(name)).findFirst().orElseThrow();
        m.setAccessible(true);
        return m.invoke(null, args);
    }

    static Method method(Class<?> c, String name) {
        for (Method m : c.getDeclaredMethods()) if (m.getName().equals(name)) { m.setAccessible(true); return m; }
        throw new IllegalArgumentException("no method " + name);
    }

    /** Vanilla data-pack registries for a new default world (same path as DedicatedServer). */
    static void loadRegistries() throws Exception {
        Path work = Files.createTempDirectory(Path.of("."), "genbench.");
        Properties props = new Properties();
        props.setProperty("online-mode", "false");
        props.setProperty("level-seed", "0");
        props.setProperty("management-server-enabled", "false");
        try (var w = Files.newOutputStream(work.resolve("server.properties"))) { props.store(w, "GenBench"); }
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

    static final class Kernel {
        final NoiseBasedChunkGenerator gen;
        final NoiseGeneratorSettings settings;
        final RandomState rs;
        final LevelHeightAccessor height;
        final PalettedContainerFactory pcf;
        final Method doCreateBiomes, doFill, buildSurface;
        final Aquifer.FluidPicker picker;
        final long zoomSeed;
        final MaterialRule rule;

        Kernel(String dim, long seed) throws Exception {
            LevelStem s = registries.lookupOrThrow(Registries.LEVEL_STEM).getValue(Identifier.parse(dim));
            if (s == null) throw new IllegalArgumentException("unknown dimension " + dim);
            DimensionType type = s.type().value();
            gen = (NoiseBasedChunkGenerator) s.generator();
            settings = gen.generatorSettings().value();
            rs = RandomState.create(registries.lookupOrThrow(Registries.NOISE), seed, settings);
            height = LevelHeightAccessor.create(type.minY(), type.height());
            pcf = PalettedContainerFactory.create(registries);
            doCreateBiomes = method(ChunkGenerator.class, "doCreateBiomes");
            doFill = method(NoiseBasedChunkGenerator.class, "doFill");
            buildSurface = method(NoiseBasedChunkGenerator.class, "buildSurface");
            picker = (Aquifer.FluidPicker) method(NoiseBasedChunkGenerator.class, "createFluidPicker").invoke(null, settings);
            zoomSeed = BiomeManager.obfuscateSeed(seed);
            rule = settings.materialRule().value();
        }

        ProtoChunk biomes(int x, int z) throws Exception {
            ProtoChunk c = new ProtoChunk(new ChunkPos(x, z), UpgradeData.EMPTY, height, pcf, null);
            doCreateBiomes.invoke(gen, Blender.empty(), rs, c);
            c.setPersistedStatus(net.minecraft.world.level.chunk.status.ChunkStatus.BIOMES);
            return c;
        }

        void terrain(Map<Long, ProtoChunk> map, BiomeManager bm, int x, int z) throws Exception {
            ProtoChunk c = map.get(ChunkPos.pack(x, z));
            NoiseSettings ns = settings.noiseSettings().clampToHeightAccessor(c.getHeightAccessorForGeneration());
            DensityVolume vol = new DensityVolume(16, ns.height(), 16, c.getPos().getMinBlockX(), ns.minY(), c.getPos().getMinBlockZ());
            try (NoiseChunk nc = new NoiseChunk(rs, Beardifier.EMPTY, settings, picker, Blender.empty(), vol)) {
                doFill.invoke(gen, nc, c);
                Set<Holder<Biome>> possible = new HashSet<>();
                for (int dz = -1; dz <= 1; dz++)
                    for (int dx = -1; dx <= 1; dx++) map.get(ChunkPos.pack(x + dx, z + dz)).collectBiomesInPalette(possible);
                buildSurface.invoke(gen, c, nc, rs, bm, possible, rule);
            }
        }

        BiomeManager biomeManager(Map<Long, ProtoChunk> map) {
            BiomeResolver r = (qx, qy, qz) -> {
                ProtoChunk c = map.get(ChunkPos.pack(QuartPos.toSection(qx), QuartPos.toSection(qz)));
                if (c == null) throw new IllegalStateException("biome lookup outside region " + qx + "," + qz);
                return c.getNoiseBiome(qx, qy, qz);
            };
            return new BiomeManager(r, zoomSeed);
        }
    }

    interface Job { void run(int i) throws Exception; }

    static void parallel(ExecutorService pool, int n, int threads, Job job) throws Exception {
        AtomicInteger next = new AtomicInteger();
        List<Future<?>> fs = new ArrayList<>();
        for (int t = 0; t < threads; t++) fs.add(pool.submit(() -> {
            for (int i; (i = next.getAndIncrement()) < n; ) job.run(i);
            return null;
        }));
        for (Future<?> f : fs) f.get();
    }

    /** Positions of rep r: the first n chunks (row-major) of a side x side square at a rep-specific origin. */
    static int[][] positions(int rep, int n) {
        int side = (int) Math.ceil(Math.sqrt(n));
        int ox = rep * 4096 - side / 2, oz = -side / 2;
        int[][] p = new int[n][2];
        for (int i = 0; i < n; i++) { p[i][0] = ox + i % side; p[i][1] = oz + i / side; }
        return p;
    }

    static void bench(String dim, long seed, int threads, int n, int reps, int warmups) throws Exception {
        Kernel k = new Kernel(dim, seed);
        ExecutorService pool = Executors.newFixedThreadPool(threads);
        for (int rep = -warmups; rep < reps; rep++) {
            int[][] pos = positions(rep + warmups, n);
            Set<Long> need = new LinkedHashSet<>();
            for (int[] p : pos) for (int dz = -1; dz <= 1; dz++) for (int dx = -1; dx <= 1; dx++) need.add(ChunkPos.pack(p[0] + dx, p[1] + dz));
            long[] keys = need.stream().mapToLong(Long::longValue).toArray();
            Map<Long, ProtoChunk> map = new ConcurrentHashMap<>(keys.length * 2);
            long t0 = System.nanoTime();
            parallel(pool, keys.length, threads, i -> {
                long key = keys[i];
                map.put(key, k.biomes(ChunkPos.getX(key), ChunkPos.getZ(key)));
            });
            long t1 = System.nanoTime();
            BiomeManager bm = k.biomeManager(map);
            parallel(pool, n, threads, i -> k.terrain(map, bm, pos[i][0], pos[i][1]));
            long t2 = System.nanoTime();
            System.out.printf(Locale.ROOT, "{\"impl\":\"java\",\"rep\":%d,\"warmup\":%b,\"chunks\":%d,\"threads\":%d,\"seconds\":%.6f,\"biome_seconds\":%.6f,\"terrain_seconds\":%.6f,\"biome_chunks\":%d,\"origin\":[%d,%d]}%n",
                    rep, rep < 0, n, threads, (t2 - t0) / 1e9, (t1 - t0) / 1e9, (t2 - t1) / 1e9, keys.length, pos[0][0], pos[0][1]);
            System.out.flush();
        }
        pool.shutdown();
    }

    static void dump(String dim, long seed, int x0, int z0, int x1, int z1, Path outDir) throws Exception {
        Kernel k = new Kernel(dim, seed);
        Files.createDirectories(outDir);
        Map<Long, ProtoChunk> map = new HashMap<>();
        for (int z = z0 - 1; z <= z1 + 1; z++) for (int x = x0 - 1; x <= x1 + 1; x++) map.put(ChunkPos.pack(x, z), k.biomes(x, z));
        BiomeManager bm = k.biomeManager(map);
        int n = 0;
        for (int z = z0; z <= z1; z++)
            for (int x = x0; x <= x1; x++) {
                k.terrain(map, bm, x, z);
                write(map.get(ChunkPos.pack(x, z)), x, z, outDir);
                n++;
            }
        System.out.println("{\"dumped\":" + n + "}");
    }

    /** mc-worldgen-diff dump format (tools/java-extractor/README.md). */
    static void write(ChunkAccess chunk, int x, int z, Path outDir) throws IOException {
        var root = new CompoundTag();
        root.putInt("DataVersion", SharedConstants.getCurrentVersion().dataVersion().version());
        root.putString("Status", "mcrs-bench:noise_surface");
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
        for (String s : names) biomeNames.add(StringTag.valueOf(s));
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
