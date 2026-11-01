// Dev-only: dumps per-block vanilla constants that mc-data does not carry (interfaces, fire odds,
// button / pressure plate BlockSetType data, sound types, copper weathering chains, block
// conversions) from the user's 26.3 server jar into JSON for crates/mc-server/src/block/vanilla.rs.
// Never shipped; production is pure Rust. Run through tools/block_data_dump.sh.
import java.io.*;
import java.nio.file.*;
import java.util.*;
import net.minecraft.SharedConstants;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.server.Bootstrap;
import net.minecraft.sounds.SoundEvent;
import net.minecraft.world.level.block.*;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.BlockSetType;
import net.minecraft.world.level.ItemLike;

public class BlockDataDump {
  static String esc(String s) { return s.replace("\\", "\\\\").replace("\"", "\\\""); }
  static String q(Object s) { return "\"" + esc(String.valueOf(s)) + "\""; }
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
  static Object staticField(Class<?> c, String name) throws Exception {
    var f = c.getDeclaredField(name);
    f.setAccessible(true);
    return f.get(null);
  }
  static String snd(SoundEvent e) { return q(e.location()); }
  static String key(Block b) { return q(BuiltInRegistries.BLOCK.getKey(b)); }
  static String rkey(Object resourceKey) throws Exception {
    // ResourceKey.identifier() in 26.x
    var m = resourceKey.getClass().getMethod("identifier");
    return q(m.invoke(resourceKey));
  }

  public static void main(String[] a) throws Exception {
    SharedConstants.tryDetectVersion();
    Bootstrap.bootStrap();
    Path out = Paths.get(a[0]);
    Files.createDirectories(out.getParent());
    FireBlock fire = (FireBlock) Blocks.FIRE;
    @SuppressWarnings("unchecked")
    var ignite = (it.unimi.dsi.fastutil.objects.Object2IntMap<Block>) field(fire, "igniteOdds");
    @SuppressWarnings("unchecked")
    var burn = (it.unimi.dsi.fastutil.objects.Object2IntMap<Block>) field(fire, "burnOdds");
    try (PrintWriter w = new PrintWriter(Files.newBufferedWriter(out))) {
      w.println("{\"blocks\":[");
      boolean first = true;
      for (Block b : BuiltInRegistries.BLOCK) {
        if (!first) w.println(",");
        first = false;
        StringBuilder sb = new StringBuilder();
        sb.append("{\"name\":").append(key(b)).append(",\"id\":").append(BuiltInRegistries.BLOCK.getId(b));
        List<String> ifs = new ArrayList<>();
        if (b instanceof LiquidBlockContainer) ifs.add("LiquidBlockContainer");
        if (b instanceof SimpleWaterloggedBlock) ifs.add("SimpleWaterloggedBlock");
        if (b instanceof BucketPickup) ifs.add("BucketPickup");
        if (b instanceof BonemealableBlock) ifs.add("BonemealableBlock");
        if (b instanceof Fallable) ifs.add("Fallable");
        if (b instanceof EntityBlock) ifs.add("EntityBlock");
        if (b instanceof WeatheringCopper) ifs.add("WeatheringCopper");
        sb.append(",\"interfaces\":[");
        for (int i = 0; i < ifs.size(); i++) { if (i > 0) sb.append(','); sb.append(q(ifs.get(i))); }
        sb.append("]");
        sb.append(",\"ignite\":").append(ignite.getInt(b)).append(",\"burn\":").append(burn.getInt(b));
        sb.append(",\"dynamic_shape\":").append(b.hasDynamicShape());
        BlockState d = b.defaultBlockState();
        var st = d.getSoundType();
        sb.append(",\"sound\":{\"break\":").append(snd(st.getBreakSound())).append(",\"step\":").append(snd(st.getStepSound()))
            .append(",\"place\":").append(snd(st.getPlaceSound())).append(",\"hit\":").append(snd(st.getHitSound()))
            .append(",\"fall\":").append(snd(st.getFallSound())).append(",\"volume\":").append(st.getVolume())
            .append(",\"pitch\":").append(st.getPitch()).append("}");
        if (b instanceof ButtonBlock) {
          BlockSetType t = (BlockSetType) field(b, "type");
          sb.append(",\"button\":{\"ticks\":").append(field(b, "ticksToStayPressed")).append(",\"arrows\":").append(t.canButtonBeActivatedByArrows())
              .append(",\"on\":").append(snd(t.buttonClickOn())).append(",\"off\":").append(snd(t.buttonClickOff())).append("}");
        }
        if (b instanceof BasePressurePlateBlock) {
          BlockSetType t = (BlockSetType) field(b, "type");
          String weight = b instanceof WeightedPressurePlateBlock ? String.valueOf(field(b, "maxWeight")) : "0";
          sb.append(",\"plate\":{\"sensitivity\":").append(q(t.pressurePlateSensitivity().name())).append(",\"max_weight\":").append(weight)
              .append(",\"on\":").append(snd(t.pressurePlateClickOn())).append(",\"off\":").append(snd(t.pressurePlateClickOff())).append("}");
        }
        if (b instanceof ConcretePowderBlock) sb.append(",\"concrete\":").append(key((Block) field(b, "concrete")));
        if (b instanceof CoralBlock || b instanceof CoralPlantBlock || b instanceof CoralFanBlock || b instanceof CoralWallFanBlock) {
          sb.append(",\"dead\":").append(key((Block) field(b, "deadBlock")));
        }
        if (b instanceof FlowerPotBlock fp) sb.append(",\"pot_content\":").append(key(fp.getPotted()));
        if (b instanceof StemBlock) {
          sb.append(",\"stem\":{\"fruit\":").append(rkey(field(b, "fruit"))).append(",\"attached\":").append(rkey(field(b, "attachedStem")))
              .append(",\"seed\":").append(rkey(field(b, "seed"))).append("}");
        }
        if (b instanceof AttachedStemBlock) {
          sb.append(",\"attached_stem\":{\"fruit\":").append(rkey(field(b, "fruit"))).append(",\"stem\":").append(rkey(field(b, "stem")))
              .append(",\"seed\":").append(rkey(field(b, "seed"))).append("}");
        }
        sb.append("}");
        w.print(sb);
      }
      w.println("],");
      // copper weathering (WeatheringCopper.NEXT_BY_BLOCK) and waxing (HoneycombItem.WAXABLES)
      w.print("\"weathering\":[");
      first = true;
      for (var e : WeatheringCopper.NEXT_BY_BLOCK.get().entrySet()) {
        if (!first) w.print(",");
        first = false;
        w.print("[" + key(e.getKey()) + "," + key(e.getValue()) + "]");
      }
      w.println("],");
      w.print("\"waxables\":[");
      first = true;
      for (var e : net.minecraft.world.item.HoneycombItem.WAXABLES.get().entrySet()) {
        if (!first) w.print(",");
        first = false;
        w.print("[" + key(e.getKey()) + "," + key(e.getValue()) + "]");
      }
      w.println("]}");
    }
    System.exit(0);
  }
}
