import com.mojang.serialization.DynamicOps;
import io.netty.buffer.ByteBuf;
import io.netty.buffer.Unpooled;
import java.io.*;
import java.nio.file.*;
import java.util.*;
import net.minecraft.SharedConstants;
import net.minecraft.core.*;
import net.minecraft.nbt.*;
import net.minecraft.network.codec.ByteBufCodecs;
import net.minecraft.resources.*;
import net.minecraft.server.Bootstrap;
import net.minecraft.server.RegistryLayer;
import net.minecraft.server.packs.PackResources;
import net.minecraft.server.packs.PackType;
import net.minecraft.server.packs.repository.*;
import net.minecraft.server.packs.resources.*;
import net.minecraft.tags.TagLoader;
import net.minecraft.world.level.validation.DirectoryValidator;

/** Dumps every synchronized registry entry encoded with the vanilla network codec.
 *  usage: NetDump <outDir> [extra pack dirs/zips...]  (files: <registry>.bin = repeated {UTF id, int len, network NBT}) */
public class NetDump {
  public static void main(String[] a) throws Exception {
    SharedConstants.tryDetectVersion();
    Bootstrap.bootStrap();
    Path out = Path.of(a[0]);
    Files.createDirectories(out);
    List<Path> extra = new ArrayList<>();
    for (int i = 1; i < a.length; i++) extra.add(Path.of(a[i]));
    PackRepository repo;
    if (extra.isEmpty()) {
      repo = ServerPacksSource.createVanillaTrustedRepository();
    } else {
      Path dir = Files.createTempDirectory("packs");
      for (Path p : extra) Files.createSymbolicLink(dir.resolve(p.getFileName()), p.toAbsolutePath());
      repo = ServerPacksSource.createPackRepository(dir, new DirectoryValidator(p -> true));
    }
    repo.reload();
    List<String> sel = new ArrayList<>();
    sel.add("vanilla");
    for (Pack p : repo.getAvailablePacks()) if (p.getId().startsWith("file/")) sel.add(p.getId());
    repo.setSelected(sel);
    List<PackResources> opened = repo.openAllSelected();
    CloseableResourceManager rm = new MultiPackResourceManager(PackType.SERVER_DATA, opened);
    LayeredRegistryAccess<RegistryLayer> layers = RegistryLayer.createRegistryAccess();
    var tags = TagLoader.loadTagsForExistingRegistries(rm, layers.getLayer(RegistryLayer.STATIC));
    RegistryAccess.Frozen ctx = layers.getAccessForLoading(RegistryLayer.WORLD);
    var lookups = TagLoader.buildUpdatedLookups(ctx, tags);
    RegistryAccess.Frozen loaded = RegistryDataLoader.load(rm, lookups, RegistryDataLoader.WORLD_REGISTRIES, Runnable::run).join();
    LayeredRegistryAccess<RegistryLayer> full = layers.replaceFrom(RegistryLayer.WORLD, loaded);
    RegistryAccess access = full.compositeAccess();
    DynamicOps<Tag> ops = access.createSerializationContext(NbtOps.INSTANCE);
    int[] total = {0};
    RegistrySynchronization.packRegistries(ops, access, Set.of(), (key, entries) -> {
      try {
        String name = key.identifier().toString().replace(':', '_').replace('/', '_');
        try (DataOutputStream o = new DataOutputStream(new BufferedOutputStream(Files.newOutputStream(out.resolve(name + ".bin"))))) {
          for (RegistrySynchronization.PackedRegistryEntry e : entries) {
            ByteBuf buf = Unpooled.buffer();
            ByteBufCodecs.TAG.encode(buf, e.data().orElseThrow());
            byte[] bytes = new byte[buf.readableBytes()];
            buf.readBytes(bytes);
            o.writeUTF(e.id().toString());
            o.writeInt(bytes.length);
            o.write(bytes);
            total[0]++;
          }
        }
        System.out.println(key.identifier() + " " + entries.size());
      } catch (IOException ex) { throw new UncheckedIOException(ex); }
    });
    System.out.println("TOTAL " + total[0]);
  }
}
