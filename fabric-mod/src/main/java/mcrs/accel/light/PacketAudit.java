package mcrs.accel.light;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardOpenOption;
import java.security.MessageDigest;
import java.util.BitSet;
import java.util.HexFormat;
import java.util.List;
import net.minecraft.network.protocol.game.ClientboundLightUpdatePacketData;
import net.minecraft.server.MinecraftServer;
import net.minecraft.world.level.ChunkPos;
import net.minecraft.world.level.chunk.LevelChunk;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.lighting.LevelLightEngine;

/**
 * Verification only, off unless system properties are set. {@code mcrs.accel.light.packetDump=<file>}:
 * at server stop, SHA-256 of the full {@code ClientboundLightUpdatePacketData} (all four masks and
 * every layer) of each overworld chunk in {@code mcrs.accel.light.packetArea=x0,z0,x1,z1}.
 * {@code mcrs.accel.light.packetEvents=<file>}: the same digest of every light-update payload a
 * chunk holder broadcasts (with its section filters).
 */
public final class PacketAudit {
    private static final String DUMP = System.getProperty("mcrs.accel.light.packetDump");
    private static final String EVENTS = System.getProperty("mcrs.accel.light.packetEvents");
    private static long sequence;

    private PacketAudit() {}

    public static void initialize() {
        truncate(DUMP);
        truncate(EVENTS);
    }

    public static void dump(MinecraftServer server) {
        if (DUMP == null) return;
        String[] area = System.getProperty("mcrs.accel.light.packetArea", "-13,-13,13,13").split(",");
        int x0 = Integer.parseInt(area[0].trim()), z0 = Integer.parseInt(area[1].trim());
        int x1 = Integer.parseInt(area[2].trim()), z1 = Integer.parseInt(area[3].trim());
        StringBuilder out = new StringBuilder("# x,z,sha256(full light packet data)\n");
        for (int z = z0; z <= z1; z++) {
            for (int x = x0; x <= x1; x++) {
                if (!(server.overworld().getChunkSource().getChunk(x, z, ChunkStatus.FULL, true) instanceof LevelChunk chunk)) {
                    out.append(x).append(',').append(z).append(",missing\n");
                    continue;
                }
                var data = new ClientboundLightUpdatePacketData(chunk.getPos(), server.overworld().getLightEngine(), null, null);
                out.append(x).append(',').append(z).append(',').append(digest(data)).append('\n');
            }
        }
        write(DUMP, out.toString());
    }

    public static synchronized void record(ChunkPos pos, LevelLightEngine engine, BitSet sky, BitSet block) {
        if (EVENTS == null || (sky.isEmpty() && block.isEmpty())) return;
        var data = new ClientboundLightUpdatePacketData(pos, engine, sky, block);
        write(EVENTS, sequence++ + "," + pos.x() + "," + pos.z() + "," + sky + "," + block + "," + digest(data) + "\n");
    }

    private static String digest(ClientboundLightUpdatePacketData data) {
        try {
            MessageDigest digest = MessageDigest.getInstance("SHA-256");
            byte[] word = new byte[8];
            for (BitSet mask : List.of(data.skyYMask(), data.blockYMask(), data.emptySkyYMask(), data.emptyBlockYMask())) {
                for (long w : mask.toLongArray()) {
                    ByteBuffer.wrap(word).order(ByteOrder.LITTLE_ENDIAN).putLong(w);
                    digest.update(word);
                }
                digest.update((byte) 0xff);
            }
            for (List<byte[]> layers : List.of(data.skyUpdates(), data.blockUpdates())) {
                for (byte[] layer : layers) digest.update(layer);
                digest.update((byte) 0xff);
            }
            return HexFormat.of().formatHex(digest.digest());
        } catch (java.security.NoSuchAlgorithmException e) {
            throw new IllegalStateException(e);
        }
    }

    private static void write(String file, String text) {
        try {
            Files.writeString(Path.of(file), text, StandardOpenOption.CREATE, StandardOpenOption.APPEND);
        } catch (java.io.IOException e) {
            LightAccel.LOG.warn("[mcrs-accel] packet audit: {}", e.toString());
        }
    }

    private static void truncate(String file) {
        if (file == null) return;
        try {
            Path p = Path.of(file).toAbsolutePath();
            Files.createDirectories(p.getParent());
            Files.writeString(p, "");
        } catch (java.io.IOException e) {
            LightAccel.LOG.warn("[mcrs-accel] packet audit: {}", e.toString());
        }
    }
}
