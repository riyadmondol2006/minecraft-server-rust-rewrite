import java.net.Proxy;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.*;

import com.mojang.authlib.services.MinecraftServicesDiscoveryService;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.registries.Registries;
import net.minecraft.nbt.*;
import net.minecraft.resources.*;
import net.minecraft.server.*;
import net.minecraft.server.dedicated.*;
import net.minecraft.server.level.ServerLevel;
import net.minecraft.server.notifications.NotificationManager;
import net.minecraft.server.packs.repository.*;
import net.minecraft.util.datafix.DataFixers;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.chunk.*;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.storage.*;

/**
 * Real-server chunk pipeline oracle for mc-worldgen (development only).
 *
 * <pre>WgPipeline &lt;seed&gt; &lt;port&gt; &lt;outdir&gt; &lt;spec&gt; [structures]</pre>
 * spec lines: {@code dim x0 z0 x1 z1 name}. For every region (in file order) the server first dumps
 * the region at {@code terrain} (noise + surface + carvers; chunks requested one by one, z then x),
 * then decorates the region plus a one-chunk margin one chunk at a time in z-then-x order
 * ({@code getChunk(x, z, FEATURES)}) and dumps the region at {@code features}. With that fixed
 * decoration order every interior chunk's content is final for the features step and reproducible.
 * Structures are disabled ({@code generate-structures=false}) unless {@code structures} is given.
 */
public class WgPipeline {
    record Region(String dim, int x0, int z0, int x1, int z1, String name) {}

    public static void main(String[] a) throws Exception {
        SharedConstants.tryDetectVersion();
        net.minecraft.server.Bootstrap.bootStrap();
        String seed = a[0];
        int port = Integer.parseInt(a[1]);
        Path out = Path.of(a[2]).toAbsolutePath();
        List<Region> regions = new ArrayList<>();
        for (String line : Files.readAllLines(Path.of(a[3]))) {
            line = line.trim();
            if (line.isEmpty() || line.startsWith("#")) continue;
            String[] f = line.split("\\s+");
            regions.add(new Region(f[0], Integer.parseInt(f[1]), Integer.parseInt(f[2]), Integer.parseInt(f[3]), Integer.parseInt(f[4]), f[5]));
        }
        // Decorating region±1 writes into region±2, so two regions of one dimension are independent
        // only when their ±2 boxes are disjoint; reject the spec otherwise (dumps would depend on order).
        for (int i = 0; i < regions.size(); i++)
            for (int j = 0; j < i; j++) {
                Region p = regions.get(i), q = regions.get(j);
                if (p.dim().equals(q.dim()) && p.x0() - 2 <= q.x1() + 2 && q.x0() - 2 <= p.x1() + 2 && p.z0() - 2 <= q.z1() + 2 && q.z0() - 2 <= p.z1() + 2)
                    throw new IllegalArgumentException("regions " + q.name() + " and " + p.name() + " are closer than 5 chunks");
            }
        boolean structures = a.length > 4 && a[4].equals("structures");
        Path work = Files.createTempDirectory(Path.of("."), "pipeline.");
        var props = new Properties();
        props.setProperty("online-mode", "false");
        props.setProperty("server-port", Integer.toString(port));
        props.setProperty("server-ip", "127.0.0.1");
        props.setProperty("level-seed", seed);
        props.setProperty("generate-structures", Boolean.toString(structures));
        props.setProperty("view-distance", "2");
        props.setProperty("simulation-distance", "2");
        props.setProperty("management-server-enabled", "false");
        props.setProperty("max-tick-time", "-1");
        props.setProperty("sync-chunk-writes", "false");
        try (var w = Files.newOutputStream(work.resolve("server.properties"))) { props.store(w, "WgPipeline"); }
        var settings = new DedicatedServerSettings(work.resolve("server.properties"));
        var access = LevelStorageSource.createDefault(work).validateAndCreateAccess("world");
        var packs = ServerPacksSource.createPackRepository(access);
        var config = (WorldLoader.InitConfig) WgOracle.invokeMain("loadOrCreateConfig", settings.getProperties(), null, false, packs);
        WorldStem stem = WorldLoader.load(config, ctx -> {
            try {
                @SuppressWarnings("unchecked")
                var r = (WorldLoader.DataLoadOutput<LevelDataAndDimensions.WorldDataAndGenSettings>) WgOracle.invokeMain("createNewWorldData", settings, ctx,
                        ctx.datapackDimensions().lookupOrThrow(Registries.LEVEL_STEM), false, false);
                return r;
            } catch (Exception e) { throw new RuntimeException(e); }
        }, WorldStem::new, ForkJoinPool.commonPool(), Runnable::run).get();
        // Skip the spawn search: it decorates chunks in scheduler order.
        stem.worldDataAndGenSettings().data().overworldData().setInitialized(true);
        var notifications = new NotificationManager();
        var services = Services.create(MinecraftServicesDiscoveryService.create(Proxy.NO_PROXY), work.toFile());
        var done = new CompletableFuture<Void>();
        var server = MinecraftServer.spin(thread -> new DedicatedServer(thread, access, packs, stem, Optional.empty(), settings, DataFixers.getDataFixer(), services, null, notifications) {
            @Override protected boolean initServer() throws java.io.IOException {
                notifications.setServer(this);
                try {
                    if (!super.initServer()) throw new IllegalStateException("server initialization failed");
                    for (Region r : regions) run(this, r, out);
                    done.complete(null);
                } catch (Throwable e) {
                    done.completeExceptionally(e);
                } finally {
                    halt(false);
                }
                return true;
            }
        });
        try {
            done.get(4, TimeUnit.HOURS);
            System.out.println("ok");
        } finally {
            server.halt(true);
        }
        System.exit(0);
    }

    static void run(MinecraftServer server, Region r, Path out) throws Exception {
        ServerLevel level = server.getLevel(ResourceKey.create(Registries.DIMENSION, Identifier.parse(r.dim())));
        if (level == null) throw new IllegalArgumentException("unknown dimension " + r.dim());
        var cache = level.getChunkSource();
        Path terrain = out.resolve(r.name()).resolve("terrain");
        Path features = out.resolve(r.name()).resolve("features");
        Files.createDirectories(terrain);
        Files.createDirectories(features);
        long t0 = System.nanoTime();
        for (int z = r.z0(); z <= r.z1(); z++)
            for (int x = r.x0(); x <= r.x1(); x++) {
                ChunkAccess c = cache.getChunk(x, z, ChunkStatus.TERRAIN, true);
                if (c.getPersistedStatus() != ChunkStatus.TERRAIN) throw new IllegalStateException("chunk " + x + "," + z + " advanced to " + c.getPersistedStatus());
                dump(level, c, x, z, terrain);
            }
        long t1 = System.nanoTime();
        for (int z = r.z0() - 1; z <= r.z1() + 1; z++)
            for (int x = r.x0() - 1; x <= r.x1() + 1; x++) {
                ChunkAccess c = cache.getChunk(x, z, ChunkStatus.FEATURES, true);
                if (c.getPersistedStatus() != ChunkStatus.FEATURES) throw new IllegalStateException("decoration order broken at " + x + "," + z + ": " + c.getPersistedStatus());
            }
        long t2 = System.nanoTime();
        for (int z = r.z0(); z <= r.z1(); z++)
            for (int x = r.x0(); x <= r.x1(); x++) dump(level, cache.getChunk(x, z, ChunkStatus.FEATURES, true), x, z, features);
        Files.writeString(out.resolve(r.name()).resolve("region.txt"), r.dim() + " " + r.x0() + " " + r.z0() + " " + r.x1() + " " + r.z1() + "\n");
        Files.writeString(out.resolve(r.name()).resolve("seed.txt"), level.getSeed() + "\n");
        System.err.printf("%s: terrain %.1f ms/chunk, features %.1f ms/chunk%n", r.name(),
                (t1 - t0) / 1e6 / ((r.x1() - r.x0() + 1) * (r.z1() - r.z0() + 1)), (t2 - t1) / 1e6 / ((r.x1() - r.x0() + 3) * (r.z1() - r.z0() + 3)));
    }

    static void dump(ServerLevel level, ChunkAccess chunk, int x, int z, Path dir) throws Exception {
        var root = new CompoundTag();
        root.putInt("DataVersion", SharedConstants.getCurrentVersion().dataVersion().version());
        root.putString("Status", chunk.getPersistedStatus().getName());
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
        var bes = new ListTag();
        if (chunk instanceof ProtoChunk proto) {
            for (var e : proto.getBlockEntities().entrySet()) bes.add(e.getValue().saveWithFullMetadata(level.registryAccess()));
            for (var e : proto.getBlockEntityNbts().entrySet()) bes.add(e.getValue().copy());
            var ents = new ListTag();
            for (CompoundTag t : proto.getEntities()) ents.add(t.copy());
            root.put("entities", ents);
            var ticks = new ListTag();
            for (var t : ((net.minecraft.world.ticks.ProtoChunkTicks<?>) proto.getBlockTicks()).scheduledTicks()) ticks.add(tick(t, BuiltInRegistries.BLOCK.getKey((Block) t.type()).toString()));
            root.put("block_ticks", ticks);
            var fticks = new ListTag();
            for (var t : ((net.minecraft.world.ticks.ProtoChunkTicks<?>) proto.getFluidTicks()).scheduledTicks())
                fticks.add(tick(t, BuiltInRegistries.FLUID.getKey((net.minecraft.world.level.material.Fluid) t.type()).toString()));
            root.put("fluid_ticks", fticks);
        }
        root.put("block_entities", bes);
        var pp = new ListTag();
        var post = chunk.getPostProcessing();
        for (int s = 0; s < post.length; s++) {
            if (post[s] == null) continue;
            for (short packed : post[s]) {
                BlockPos p = ProtoChunk.unpackOffsetCoordinates(packed, chunk.getSectionYFromSectionIndex(s), chunk.getPos());
                pp.add(new IntArrayTag(new int[]{p.getX(), p.getY(), p.getZ()}));
            }
        }
        root.put("post_processing", pp);
        try (var stream = new java.io.DataOutputStream(new java.io.BufferedOutputStream(Files.newOutputStream(dir.resolve("c." + x + "." + z + ".nbt"))))) {
            NbtIo.write(root, stream);
        }
    }

    static CompoundTag tick(net.minecraft.world.ticks.SavedTick<?> t, String type) {
        var c = new CompoundTag();
        c.putString("i", type);
        c.putInt("x", t.pos().getX());
        c.putInt("y", t.pos().getY());
        c.putInt("z", t.pos().getZ());
        c.putInt("t", t.delay());
        c.putInt("p", t.priority().getValue());
        return c;
    }
}
