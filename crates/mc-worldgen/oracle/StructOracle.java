import java.io.*;
import java.lang.reflect.*;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.*;

import net.minecraft.SharedConstants;
import net.minecraft.core.*;
import net.minecraft.core.registries.Registries;
import net.minecraft.nbt.*;
import net.minecraft.resources.*;
import net.minecraft.server.*;
import net.minecraft.server.dedicated.*;
import net.minecraft.server.packs.repository.*;
import net.minecraft.world.level.*;
import net.minecraft.world.level.block.*;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.biome.Climate;
import net.minecraft.world.level.biome.*;
import net.minecraft.world.level.levelgen.blending.Blender;
import net.minecraft.world.level.levelgen.material.rule.MaterialRule;
import net.minecraft.world.level.storage.*;
import net.minecraft.world.level.chunk.*;
import net.minecraft.world.level.dimension.*;
import net.minecraft.world.level.levelgen.*;
import net.minecraft.world.level.levelgen.structure.*;
import net.minecraft.world.level.levelgen.structure.pieces.*;
import net.minecraft.world.level.levelgen.structure.placement.*;
import net.minecraft.world.level.levelgen.structure.templatesystem.StructureTemplateManager;
import net.minecraft.world.level.levelgen.NoiseChunk;
import net.minecraft.util.datafix.DataFixers;

/** Structure oracle for mcrs differential tests (development only). */
public class StructOracle {
    public static void main(String[] a) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        try {
            switch (a[0]) {
                case "blocks" -> blocks(Path.of(a[1]));
                case "terrain" -> terrain(a[1], Long.parseLong(a[2]), Integer.parseInt(a[3]), Integer.parseInt(a[4]),
                        Integer.parseInt(a[5]), Integer.parseInt(a[6]), Path.of(a[7]));
                case "debug" -> debug(a[1], Long.parseLong(a[2]), Integer.parseInt(a[3]), Integer.parseInt(a[4]), a[5]);
                case "starts" -> starts(a[1], Long.parseLong(a[2]), Integer.parseInt(a[3]), Integer.parseInt(a[4]),
                        Integer.parseInt(a[5]), Integer.parseInt(a[6]), Path.of(a[7]));
                default -> throw new IllegalArgumentException("unknown command " + a[0]);
            }
        } catch (Throwable t) {
            t.printStackTrace();
            System.exit(1);
        }
        System.exit(0);
    }

    /** `isFaceSturdy(DOWN, SupportType.CENTER)` (canSupportCenter minus the unstable-bottom tag). */
    static boolean supportsCenterDown(BlockState s) {
        return s.isFaceSturdy(EmptyBlockGetter.INSTANCE, BlockPos.ZERO, Direction.DOWN, net.minecraft.world.level.block.SupportType.CENTER);
    }

    /** Per state: rotate(cw90, cw180, ccw90), mirror(left_right, front_back) ids, flags (u16), center support (u8). */
    static void blocks(Path out) throws IOException {
        int n = Block.BLOCK_STATE_REGISTRY.size();
        try (var o = new DataOutputStream(new BufferedOutputStream(Files.newOutputStream(out)))) {
            o.writeInt(n);
            for (int i = 0; i < n; i++) {
                BlockState s = Block.BLOCK_STATE_REGISTRY.byId(i);
                o.writeShort(Block.getId(s.rotate(Rotation.CLOCKWISE_90)));
                o.writeShort(Block.getId(s.rotate(Rotation.CLOCKWISE_180)));
                o.writeShort(Block.getId(s.rotate(Rotation.COUNTERCLOCKWISE_90)));
                o.writeShort(Block.getId(s.mirror(Mirror.LEFT_RIGHT)));
                o.writeShort(Block.getId(s.mirror(Mirror.FRONT_BACK)));
                int flags = 0;
                if (s.getBlock().hasDynamicShape()) flags |= 1;
                if (s.isCollisionShapeFullBlock(EmptyBlockGetter.INSTANCE, BlockPos.ZERO)) flags |= 2;
                if (s.liquid()) flags |= 4;
                if (s.getBlock() instanceof LiquidBlockContainer) flags |= 8;
                if (s.isFaceSturdy(EmptyBlockGetter.INSTANCE, BlockPos.ZERO, Direction.UP)) flags |= 16;
                if (Block.isShapeFullBlock(s.getShape(EmptyBlockGetter.INSTANCE, BlockPos.ZERO))) flags |= 32;
                if (s.isSolidRender()) flags |= 64;
                if (s.getBlock() instanceof SimpleWaterloggedBlock) flags |= 128;
                if (s.getBlock() instanceof FallingBlock) flags |= 256;
                for (Direction d : Direction.values())
                    if (s.isFaceSturdy(EmptyBlockGetter.INSTANCE, BlockPos.ZERO, d)) flags |= 512 << d.ordinal();
                o.writeShort(flags);
                o.writeByte(supportsCenterDown(s) ? 1 : 0);
            }
        }
        System.out.println("ok " + n);
    }

    // ---------------------------------------------------------------- world bootstrap (no server)
    static Object invokeMain(String name, Object... args) throws Exception {
        Method m = Arrays.stream(Main.class.getDeclaredMethods()).filter(x -> x.getName().equals(name)).findFirst().orElseThrow();
        m.setAccessible(true);
        return m.invoke(null, args);
    }

    static RegistryAccess registries;
    static WorldStem worldStem;
    static LevelStorageSource.LevelStorageAccess access;

    static void loadRegistries() throws Exception {
        Path work = Files.createTempDirectory(Path.of("."), "session.");
        Properties props = new Properties();
        props.setProperty("online-mode", "false");
        props.setProperty("server-port", "25741");
        props.setProperty("level-seed", "0");
        props.setProperty("management-server-enabled", "false");
        try (var w = Files.newOutputStream(work.resolve("server.properties"))) { props.store(w, "StructOracle"); }
        var settings = new DedicatedServerSettings(work.resolve("server.properties"));
        access = LevelStorageSource.createDefault(work).validateAndCreateAccess("world");
        var packs = ServerPacksSource.createPackRepository(access);
        var config = (WorldLoader.InitConfig) invokeMain("loadOrCreateConfig", settings.getProperties(), null, false, packs);
        worldStem = WorldLoader.load(config, ctx -> {
            try {
                @SuppressWarnings("unchecked")
                var r = (WorldLoader.DataLoadOutput<LevelDataAndDimensions.WorldDataAndGenSettings>) invokeMain("createNewWorldData", settings, ctx,
                        ctx.datapackDimensions().lookupOrThrow(Registries.LEVEL_STEM), false, false);
                return r;
            } catch (Exception e) { throw new RuntimeException(e); }
        }, WorldStem::new, ForkJoinPool.commonPool(), Runnable::run).get();
        registries = worldStem.registries().compositeAccess();
    }

    static LevelStem stem(String dim) {
        LevelStem s = registries.lookupOrThrow(Registries.LEVEL_STEM).getValue(Identifier.parse(dim));
        if (s == null) throw new IllegalArgumentException("unknown dimension " + dim);
        return s;
    }

    /** vanilla createStructures on fresh ProtoChunks for [x0..x1]x[z0..z1]; writes gzip NBT
     *  {starts: [createTag...], rings: [[set, x, z]...], sets: [possible set ids]}. */
    static void starts(String dim, long seed, int x0, int z0, int x1, int z1, Path out) throws Exception {
        loadRegistries();
        LevelStem s = stem(dim);
        DimensionType type = s.type().value();
        NoiseBasedChunkGenerator gen = (NoiseBasedChunkGenerator) s.generator();
        NoiseGeneratorSettings settings = gen.generatorSettings().value();
        RandomState rs = RandomState.create(registries.lookupOrThrow(Registries.NOISE), seed, settings);
        ChunkGeneratorStructureState state = gen.createState(registries.lookupOrThrow(Registries.STRUCTURE_SET), rs, seed);
        state.ensureStructuresGenerated();
        var tm = new StructureTemplateManager(worldStem.resourceManager(), access, DataFixers.getDataFixer(), registries.lookupOrThrow(Registries.BLOCK));
        var sm = new StructureManager(null, new WorldOptions(seed, true, false), null);
        var sctx = new StructurePieceSerializationContext(worldStem.resourceManager(), registries, tm);
        var levelKey = ResourceKey.create(Registries.DIMENSION, Identifier.parse(dim));
        LevelHeightAccessor height = LevelHeightAccessor.create(type.minY(), type.height());
        PalettedContainerFactory pcf = PalettedContainerFactory.create(registries);
        var root = new CompoundTag();
        var list = new ListTag();
        long t0 = System.nanoTime();
        int n = 0;
        for (int z = z0; z <= z1; z++)
            for (int x = x0; x <= x1; x++) {
                var pos = new ChunkPos(x, z);
                ProtoChunk c = new ProtoChunk(pos, UpgradeData.EMPTY, height, pcf, null);
                gen.createStructures(registries, state, sm, c, tm, levelKey);
                for (var e : c.getAllStarts().entrySet()) {
                    if (e.getValue().isValid()) { list.add(e.getValue().createTag(sctx, pos)); n++; }
                }
            }
        root.put("starts", list);
        var sets = new ListTag();
        var rings = new ListTag();
        for (var set : state.possibleStructureSets()) {
            sets.add(StringTag.valueOf(set.unwrapKey().orElseThrow().identifier().toString()));
            if (set.value().placement() instanceof ConcentricRingsStructurePlacement p) {
                for (ChunkPos cp : state.getRingPositionsFor(p)) {
                    var t = new CompoundTag();
                    t.putString("set", set.unwrapKey().orElseThrow().identifier().toString());
                    t.putInt("x", cp.x()); t.putInt("z", cp.z());
                    rings.add(t);
                }
            }
        }
        root.put("sets", sets);
        root.put("rings", rings);
        NbtIo.writeCompressed(root, out);
        System.err.printf("starts: %d valid starts in %d chunks, %.1f s%n", n, (x1 - x0 + 1) * (z1 - z0 + 1), (System.nanoTime() - t0) / 1e9);
        System.out.println("ok " + n);
    }

    /** Trace a structure attempt at one chunk with vanilla's GenerationContext. */
    static void debug(String dim, long seed, int cx, int cz, String structureId) throws Exception {
        loadRegistries();
        LevelStem s = stem(dim);
        DimensionType type = s.type().value();
        NoiseBasedChunkGenerator gen = (NoiseBasedChunkGenerator) s.generator();
        RandomState rs = RandomState.create(registries.lookupOrThrow(Registries.NOISE), seed, gen.generatorSettings().value());
        var structure = registries.lookupOrThrow(Registries.STRUCTURE).getValue(Identifier.parse(structureId));
        var tm = new StructureTemplateManager(worldStem.resourceManager(), access, DataFixers.getDataFixer(), registries.lookupOrThrow(Registries.BLOCK));
        LevelHeightAccessor height = LevelHeightAccessor.create(type.minY(), type.height());
        var sampler = rs.createClimateSampler(net.minecraft.world.level.levelgen.densityfunction.SamplerContext.builder().enableCaches().build());
        var pos = new ChunkPos(cx, cz);
        var ctx = new Structure.GenerationContext(registries, gen, gen.getBiomeSource(), sampler, rs, tm, seed, pos, height, structure.biomes()::contains);
        int mx = pos.getMiddleBlockX(), mz = pos.getMiddleBlockZ();
        System.out.println("could_exist_on_top_of_center = " + ctx.couldValidBiomeExistOnTopOfChunkCenter());
        int y = gen.getFirstOccupiedHeight(mx, mz, Heightmap.Types.OCEAN_FLOOR_WG, height, rs);
        System.out.println("first occupied OCEAN_FLOOR_WG at " + mx + "," + mz + " = " + y);
        System.out.println("first occupied WORLD_SURFACE_WG = " + gen.getFirstOccupiedHeight(mx, mz, Heightmap.Types.WORLD_SURFACE_WG, height, rs));
        var b = ctx.biomeResolver().getNoiseBiome(mx >> 2, y >> 2, mz >> 2);
        System.out.println("cached point biome = " + b.unwrapKey().orElseThrow().identifier());
        var fresh = gen.getBiomeSource().createUncachedResolver(rs);
        for (int qy = (y >> 2) - 3; qy <= (y >> 2) + 3; qy++)
            System.out.println("  qy " + qy + ": " + fresh.getNoiseBiome(mx >> 2, qy, mz >> 2).unwrapKey().orElseThrow().identifier());
        var ctx2 = new Structure.GenerationContext(registries, gen, gen.getBiomeSource(), rs.createClimateSampler(net.minecraft.world.level.levelgen.densityfunction.SamplerContext.builder().enableCaches().build()), rs, tm, seed, pos, height, structure.biomes()::contains);
        var stub = structure.findValidGenerationPoint(ctx2);
        System.out.println("findValidGenerationPoint = " + stub.map(x -> x.position().toString()).orElse("none"));
        var tp = Climate.class;
        var t = sampler.sample(mx >> 2, y >> 2, mz >> 2);
        System.out.println("target " + t);
    }

    static Method method(Class<?> c, String name) {
        for (Method m : c.getDeclaredMethods()) if (m.getName().equals(name)) { m.setAccessible(true); return m; }
        throw new IllegalArgumentException("no method " + name);
    }

    /** A WorldGenLevel proxy that only answers getChunk from a map (createReferences, Beardifier). */
    static WorldGenLevel chunkProxy(Map<Long, ProtoChunk> chunks) {
        return (WorldGenLevel) java.lang.reflect.Proxy.newProxyInstance(StructOracle.class.getClassLoader(), new Class<?>[]{WorldGenLevel.class}, (proxy, m, args) -> {
            if (m.getName().equals("getChunk") && args != null && args.length >= 2 && args[0] instanceof Integer x && args[1] instanceof Integer z) {
                ProtoChunk c = chunks.get(ChunkPos.pack(x, z));
                if (c == null) throw new IllegalStateException("chunk outside oracle region " + x + "," + z);
                return c;
            }
            if (m.getName().equals("registryAccess")) return registries;
            if (m.getName().equals("hashCode")) return System.identityHashCode(proxy);
            if (m.getName().equals("equals")) return proxy == args[0];
            throw new UnsupportedOperationException(m.toString());
        });
    }

    /** Terrain (noise + surface, no carvers) with vanilla's Beardifier from the region's structures. */
    static void terrain(String dim, long seed, int x0, int z0, int x1, int z1, Path outDir) throws Exception {
        loadRegistries();
        Files.createDirectories(outDir);
        LevelStem s = stem(dim);
        DimensionType type = s.type().value();
        NoiseBasedChunkGenerator gen = (NoiseBasedChunkGenerator) s.generator();
        NoiseGeneratorSettings settings = gen.generatorSettings().value();
        RandomState rs = RandomState.create(registries.lookupOrThrow(Registries.NOISE), seed, settings);
        ChunkGeneratorStructureState state = gen.createState(registries.lookupOrThrow(Registries.STRUCTURE_SET), rs, seed);
        state.ensureStructuresGenerated();
        var tm = new StructureTemplateManager(worldStem.resourceManager(), access, DataFixers.getDataFixer(), registries.lookupOrThrow(Registries.BLOCK));
        var opts = new WorldOptions(seed, true, false);
        var levelKey = ResourceKey.create(Registries.DIMENSION, Identifier.parse(dim));
        LevelHeightAccessor height = LevelHeightAccessor.create(type.minY(), type.height());
        PalettedContainerFactory pcf = PalettedContainerFactory.create(registries);
        Map<Long, ProtoChunk> chunks = new HashMap<>();
        var sm0 = new StructureManager(null, opts, null);
        for (int z = z0 - 8; z <= z1 + 8; z++)
            for (int x = x0 - 8; x <= x1 + 8; x++) {
                ProtoChunk c = new ProtoChunk(new ChunkPos(x, z), UpgradeData.EMPTY, height, pcf, null);
                gen.createStructures(registries, state, sm0, c, tm, levelKey);
                c.setPersistedStatus(net.minecraft.world.level.chunk.status.ChunkStatus.STRUCTURE_STARTS);
                chunks.put(ChunkPos.pack(x, z), c);
            }
        WorldGenLevel proxy = chunkProxy(chunks);
        var sm = new StructureManager(proxy, opts, null);
        for (int z = z0; z <= z1; z++)
            for (int x = x0; x <= x1; x++) gen.createReferences(proxy, sm, chunks.get(ChunkPos.pack(x, z)));
        Method doCreateBiomes = method(ChunkGenerator.class, "doCreateBiomes");
        Method doFill = method(NoiseBasedChunkGenerator.class, "doFill");
        Method buildSurface = method(NoiseBasedChunkGenerator.class, "buildSurface");
        Aquifer.FluidPicker picker = (Aquifer.FluidPicker) method(NoiseBasedChunkGenerator.class, "createFluidPicker").invoke(null, settings);
        for (int z = z0 - 1; z <= z1 + 1; z++)
            for (int x = x0 - 1; x <= x1 + 1; x++) {
                ProtoChunk c = chunks.get(ChunkPos.pack(x, z));
                doCreateBiomes.invoke(gen, Blender.empty(), rs, c);
                c.setPersistedStatus(net.minecraft.world.level.chunk.status.ChunkStatus.BIOMES);
            }
        BiomeResolver regionBiomes = (qx, qy, qz) -> chunks.get(ChunkPos.pack(QuartPos.toSection(qx), QuartPos.toSection(qz))).getNoiseBiome(qx, qy, qz);
        BiomeManager bm = new BiomeManager(regionBiomes, BiomeManager.obfuscateSeed(seed));
        MaterialRule rule = settings.materialRule().value();
        int bearded = 0;
        for (int z = z0; z <= z1; z++)
            for (int x = x0; x <= x1; x++) {
                ProtoChunk c = chunks.get(ChunkPos.pack(x, z));
                Beardifier b = Beardifier.forStructuresInChunk(sm, c.getPos());
                if (b != Beardifier.EMPTY) bearded++;
                NoiseSettings ns = settings.noiseSettings().clampToHeightAccessor(c.getHeightAccessorForGeneration());
                var vol = new net.minecraft.world.level.levelgen.densityfunction.DensityVolume(16, ns.height(), 16, c.getPos().getMinBlockX(), ns.minY(), c.getPos().getMinBlockZ());
                try (NoiseChunk nc = new NoiseChunk(rs, b, settings, picker, Blender.empty(), vol)) {
                    doFill.invoke(gen, nc, c);
                    Set<Holder<Biome>> possible = new HashSet<>();
                    for (int dz = -1; dz <= 1; dz++)
                        for (int dx = -1; dx <= 1; dx++) chunks.get(ChunkPos.pack(x + dx, z + dz)).collectBiomesInPalette(possible);
                    buildSurface.invoke(gen, c, nc, rs, bm, possible, rule);
                }
                dump(c, x, z, outDir);
            }
        System.out.println("ok bearded " + bearded);
    }

    static void dump(ChunkAccess chunk, int x, int z, Path outDir) throws IOException {
        var root = new CompoundTag();
        root.putInt("DataVersion", SharedConstants.getCurrentVersion().dataVersion().version());
        root.putString("Status", "mcrs:noise_surface_beard");
        root.putInt("xPos", x);
        root.putInt("zPos", z);
        var sections = new ListTag();
        int index = 0;
        for (var section : chunk.getSections()) {
            var tag = new CompoundTag();
            tag.putByte("Y", (byte) (chunk.getMinSectionY() + index++));
            int[] blocks = new int[4096];
            for (int y = 0; y < 16; y++) for (int zz = 0; zz < 16; zz++) for (int xx = 0; xx < 16; xx++)
                blocks[(y * 16 + zz) * 16 + xx] = Block.getId(section.getBlockState(xx, y, zz));
            tag.putIntArray("block_states", blocks);
            sections.add(tag);
        }
        root.put("sections", sections);
        try (var stream = new DataOutputStream(new BufferedOutputStream(Files.newOutputStream(outDir.resolve("c." + x + "." + z + ".nbt"))))) {
            NbtIo.write(root, stream);
        }
    }
}
