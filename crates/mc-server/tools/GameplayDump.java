// Dev-only: dumps per-block/per-item class hierarchies and block constants from the user's
// 26.3 server jar for mc-server's generated gameplay tables. Never shipped; production is pure Rust.
import java.io.*;
import java.nio.file.*;
import java.util.*;
import net.minecraft.SharedConstants;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.item.BlockItem;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.ChestBlock;
import net.minecraft.world.level.block.DoorBlock;
import net.minecraft.world.level.block.FenceGateBlock;
import net.minecraft.world.level.block.TrapDoorBlock;
import net.minecraft.world.level.block.state.properties.BlockSetType;
import net.minecraft.world.level.block.state.properties.WoodType;
import net.minecraft.sounds.SoundEvent;

public class GameplayDump {
  static String esc(String s) { return s.replace("\\", "\\\\").replace("\"", "\\\""); }
  static String chain(Class<?> c, Class<?> stop) {
    StringBuilder sb = new StringBuilder("[");
    boolean first = true;
    for (Class<?> k = c; k != null && k != Object.class; k = k.getSuperclass()) {
      if (!first) sb.append(',');
      first = false;
      String n = k.getName();
      int i = n.lastIndexOf('.');
      sb.append('"').append(esc(n.substring(i + 1).replace('$', '.'))).append('"');
      if (k == stop) break;
    }
    return sb.append(']').toString();
  }
  static Object field(Object o, String name) throws Exception {
    for (Class<?> k = o.getClass(); k != null; k = k.getSuperclass()) {
      try {
        var f = k.getDeclaredField(name);
        f.setAccessible(true);
        return f.get(o);
      } catch (NoSuchFieldException e) { }
    }
    throw new NoSuchFieldException(name);
  }
  static String snd(SoundEvent e) { return "\"" + e.location() + "\""; }
  // open sound, close sound, opens by hand (doors/trapdoors/gates/chests)
  static String sounds(Block b) throws Exception {
    if (b instanceof DoorBlock d) {
      BlockSetType t = d.type();
      return ",\"open_sound\":" + snd(t.doorOpen()) + ",\"close_sound\":" + snd(t.doorClose()) + ",\"by_hand\":" + t.canOpenByHand();
    }
    if (b instanceof TrapDoorBlock) {
      BlockSetType t = (BlockSetType) field(b, "type");
      return ",\"open_sound\":" + snd(t.trapdoorOpen()) + ",\"close_sound\":" + snd(t.trapdoorClose()) + ",\"by_hand\":" + t.canOpenByHand();
    }
    if (b instanceof FenceGateBlock) {
      WoodType t = (WoodType) field(b, "type");
      return ",\"open_sound\":" + snd(t.fenceGateOpen()) + ",\"close_sound\":" + snd(t.fenceGateClose()) + ",\"by_hand\":true";
    }
    if (b instanceof ChestBlock c) {
      return ",\"open_sound\":" + snd(c.getOpenChestSound()) + ",\"close_sound\":" + snd(c.getCloseChestSound()) + ",\"by_hand\":true";
    }
    return "";
  }
  public static void main(String[] a) throws Exception {
    SharedConstants.tryDetectVersion();
    Bootstrap.bootStrap();
    Path out = Paths.get(a[0]);
    Files.createDirectories(out.getParent());
    try (PrintWriter w = new PrintWriter(Files.newBufferedWriter(out))) {
      w.println("{\"blocks\":[");
      boolean first = true;
      for (Block b : BuiltInRegistries.BLOCK) {
        if (!first) w.println(",");
        first = false;
        w.print("{\"name\":\"" + BuiltInRegistries.BLOCK.getKey(b) + "\",\"id\":" + BuiltInRegistries.BLOCK.getId(b)
            + ",\"classes\":" + chain(b.getClass(), Block.class)
            + ",\"item\":\"" + BuiltInRegistries.ITEM.getKey(b.asItem()) + "\""
            + ",\"friction\":" + b.getFriction() + ",\"speed_factor\":" + b.getSpeedFactor()
            + ",\"jump_factor\":" + b.getJumpFactor() + ",\"bounce_restitution\":" + b.getBounceRestitution() + sounds(b)
            + ",\"place_sound\":" + snd(b.defaultBlockState().getSoundType().getPlaceSound())
            + ",\"sound_volume\":" + b.defaultBlockState().getSoundType().getVolume()
            + ",\"sound_pitch\":" + b.defaultBlockState().getSoundType().getPitch() + "}");
      }
      w.println("],\"items\":[");
      first = true;
      for (var it : BuiltInRegistries.ITEM) {
        if (!first) w.println(",");
        first = false;
        String block = it instanceof BlockItem bi ? "\"" + BuiltInRegistries.BLOCK.getKey(bi.getBlock()) + "\"" : "null";
        String wall = "";
        if (it instanceof net.minecraft.world.item.StandingAndWallBlockItem sw) {
          Block wb = (Block) field(sw, "wallBlock");
          Object dir = field(sw, "attachmentDirection");
          wall = ",\"wall_block\":\"" + BuiltInRegistries.BLOCK.getKey(wb) + "\",\"attach\":\"" + dir.toString().toLowerCase() + "\"";
        }
        w.print("{\"name\":\"" + BuiltInRegistries.ITEM.getKey(it) + "\",\"classes\":" + chain(it.getClass(), net.minecraft.world.item.Item.class)
            + ",\"block\":" + block + wall + "}");
      }
      w.println("]}");
    }
    System.exit(0);
  }
}
