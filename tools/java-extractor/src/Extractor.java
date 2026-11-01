import com.google.gson.*;
import com.mojang.serialization.JsonOps;
import net.minecraft.SharedConstants;
import net.minecraft.server.Bootstrap;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.core.BlockPos;
import net.minecraft.world.level.EmptyBlockGetter;
import net.minecraft.world.level.block.*;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.phys.shapes.VoxelShape;
import net.minecraft.world.item.*;
import net.minecraft.core.component.DataComponentMap;
import java.nio.file.*;
import java.util.*;

@SuppressWarnings("deprecation")
public class Extractor {
 static final java.io.PrintStream OUTPUT=System.out;
 static final Gson JSON = new GsonBuilder().serializeSpecialFloatingPointValues().create();
 static Map<String,String> args = new HashMap<>();
 static String opt(String n, String d) { return args.getOrDefault(n,d); }
 static int number(String n, int d) { return Integer.parseInt(opt(n,""+d)); }
 static Path path(String n,String d) { Path p=Path.of(opt(n,d)); return p.isAbsolute()?p:Path.of(System.getProperty("mcrs.root")).resolve(p); }
 static void write(Path dir,String name,Object value) throws Exception { Files.createDirectories(dir); Files.writeString(dir.resolve(name+".json"),JSON.toJson(value)); }
 static Object shape(VoxelShape s) { return s.toAabbs().stream().map(a->new double[]{a.minX,a.minY,a.minZ,a.maxX,a.maxY,a.maxZ}).toList(); }
 static final List<BlockPos> PROBES=new ArrayList<>();
 static { var r=new Random(26_3L); PROBES.add(BlockPos.ZERO); for(int i=0;i<31;i++) PROBES.add(new BlockPos(r.nextInt(-30_000_000,30_000_000),r.nextInt(-64,320),r.nextInt(-30_000_000,30_000_000))); }
 static float invokeFloat(Block b,String name) { try { var m=net.minecraft.world.level.block.state.BlockBehaviour.class.getDeclaredMethod(name); m.setAccessible(true); return (float)m.invoke(b); } catch(ReflectiveOperationException e) { throw new RuntimeException(e); } }
 static String key(VoxelShape s) { return JSON.toJson(shape(s)); }
 // vanilla: BlockBehaviour.BlockStateBase.getOffset; base + getOffset(q) must reproduce vanilla's shape bit-exactly at every probe.
 static boolean moves(BlockState s,java.util.function.Function<BlockPos,VoxelShape> at) {
  var origin=key(at.apply(BlockPos.ZERO)); return s.hasOffsetFunction() && !PROBES.stream().allMatch(q->key(at.apply(q)).equals(origin));
 }
 static Object base(BlockState s,java.util.function.Function<BlockPos,VoxelShape> at) {
  var origin=at.apply(BlockPos.ZERO);
  if(!moves(s,at)) return shape(origin);
  var o=s.getOffset(BlockPos.ZERO); var base=origin.move(-o.x,-o.y,-o.z);
  for(var q:PROBES) { var v=s.getOffset(q); if(!key(base.move(v.x,v.y,v.z)).equals(key(at.apply(q)))) throw new IllegalStateException("offset shape not reproducible: "+s+" at "+q); }
  return shape(base);
 }
 public static void main(String[] argv) throws Exception {
  if(argv.length==0) throw new IllegalArgumentException("expected extract, worldgen, sample, biome or random");
  for(int i=1;i<argv.length;i+=2) { if(i+1==argv.length || !argv[i].startsWith("--")) throw new IllegalArgumentException("expected --key value"); args.put(argv[i].substring(2),argv[i+1]); }
  SharedConstants.tryDetectVersion(); Bootstrap.bootStrap();
  try { switch(argv[0]) { case "extract" -> extract(); case "worldgen","sample","biome" -> Oracle.run(argv[0]); case "random" -> random(); default -> throw new IllegalArgumentException("unknown command"); } }
  catch(Throwable e) { e.printStackTrace(); System.exit(1); }
  System.exit(0);
 }
 static void random() {
  long seed=net.minecraft.world.level.levelgen.WorldOptions.parseSeed(opt("seed","0")).orElseThrow();
  var r=new net.minecraft.world.level.levelgen.XoroshiroRandomSource(seed).forkPositional().at(number("x",0),number("y",0),number("z",0));
  int n=number("count",10); if(n<0||n>100000) throw new IllegalArgumentException("count out of range");
  var values=new ArrayList<Long>(); for(int i=0;i<n;i++) values.add(r.nextLong()); OUTPUT.println(JSON.toJson(values));
 }
 static void extract() throws Exception {
  Files.writeString(Path.of("server.properties"), "");
  var stem=Oracle.load(new net.minecraft.server.dedicated.DedicatedServerSettings(Path.of("server.properties")), net.minecraft.server.packs.repository.ServerPacksSource.createVanillaTrustedRepository());
  var ops=stem.registries().compositeAccess().createSerializationContext(JsonOps.INSTANCE);
  var out=path("out","reference/extracted"); var rows=new ArrayList<Object>(); var g=EmptyBlockGetter.INSTANCE; var p=BlockPos.ZERO;
  for(BlockState s:Block.BLOCK_STATE_REGISTRY) {
   var b=s.getBlock(); var m=new LinkedHashMap<String,Object>();
   m.put("id",Block.getId(s)); m.put("hardness",s.getDestroySpeed(g,p)); m.put("resistance",b.getExplosionResistance()); m.put("friction",b.getFriction()); m.put("speed_factor",b.getSpeedFactor()); m.put("jump_factor",b.getJumpFactor());
   m.put("light_emission",s.getLightEmission()); m.put("light_block",s.getLightDampening()); m.put("skylight",s.propagatesSkylightDown()); m.put("can_occlude",s.canOcclude()); m.put("solid",s.isSolid()); m.put("solid_render",s.isSolidRender()); m.put("replaceable",s.canBeReplaced()); m.put("correct_tool",s.requiresCorrectToolForDrops()); m.put("random_tick",s.isRandomlyTicking()); m.put("block_entity",s.hasBlockEntity());
   if(s.hasBlockEntity() && b instanceof EntityBlock eb) { var be=eb.newBlockEntity(p,s); if(be!=null) m.put("block_entity_type",BuiltInRegistries.BLOCK_ENTITY_TYPE.getKey(be.getType()).toString()); }
   var f=s.getFluidState(); m.put("fluid",Map.of("type",BuiltInRegistries.FLUID.getKey(f.getType()).toString(),"amount",f.getAmount(),"source",f.isSource()));
   // Evaluate context-dependent geometry and predicates against an empty world at origin.
   // Offset blocks move collision/outline/support by getOffset(pos); store the unmoved base shape (verified below).
   m.put("collision",base(s,q->s.getCollisionShape(g,q))); m.put("outline",base(s,q->s.getShape(g,q))); m.put("support",base(s,q->s.getBlockSupportShape(g,q))); m.put("occlusion",shape(s.getOcclusionShape()));
   m.put("collision_offset",moves(s,q->s.getCollisionShape(g,q))); m.put("outline_offset",moves(s,q->s.getShape(g,q))); m.put("support_offset",moves(s,q->s.getBlockSupportShape(g,q)));
   m.put("max_horizontal_offset",invokeFloat(b,"getMaxHorizontalOffset")); m.put("max_vertical_offset",invokeFloat(b,"getMaxVerticalOffset"));
   m.put("map_color",s.getMapColor(g,p).id); m.put("instrument",s.instrument().getSerializedName()); m.put("push_reaction",s.getPistonPushReaction().name()); m.put("air",s.isAir()); m.put("ignited_by_lava",s.ignitedByLava()); m.put("emissive",s.emissiveRendering()); m.put("redstone_conductor",s.isRedstoneConductor(g,p)); m.put("suffocating",s.isSuffocating(g,p)); m.put("has_offset",s.hasOffsetFunction()); m.put("offset_type",!s.hasOffsetFunction()?"NONE":s.getOffset(p).y!=0?"XYZ":"XZ");
   for(String key:List.of("collision","outline","support","occlusion")) {
    @SuppressWarnings("unchecked") var boxes=(List<double[]>)m.get(key);
    m.put(key+"_empty",boxes.isEmpty()); m.put(key+"_full",boxes.size()==1 && Arrays.equals(boxes.getFirst(),new double[]{0,0,0,1,1,1}));
   }
   var sound=s.getSoundType(); m.put("sound",Map.of("volume",sound.getVolume(),"pitch",sound.getPitch(),"break",BuiltInRegistries.SOUND_EVENT.getKey(sound.getBreakSound()).toString(),"step",BuiltInRegistries.SOUND_EVENT.getKey(sound.getStepSound()).toString(),"place",BuiltInRegistries.SOUND_EVENT.getKey(sound.getPlaceSound()).toString()));
   rows.add(m);
  } write(out,"blocks",rows);
  rows.clear();
  for(var item:BuiltInRegistries.ITEM) { var st=item.getDefaultInstance(); var m=new LinkedHashMap<String,Object>(); m.put("id",BuiltInRegistries.ITEM.getId(item)); m.put("name",BuiltInRegistries.ITEM.getKey(item).toString()); m.put("max_stack_size",st.getMaxStackSize()); m.put("max_damage",st.getMaxDamage()); m.put("rarity",st.getRarity().name()); if(item instanceof BlockItem bi) m.put("block",BuiltInRegistries.BLOCK.getId(bi.getBlock())); m.put("components",DataComponentMap.CODEC.encodeStart(ops,item.components()).getOrThrow()); rows.add(m); } write(out,"items",rows);
  rows.clear();
  for(var e:BuiltInRegistries.ENTITY_TYPE) { var d=e.getDimensions(); var m=new LinkedHashMap<String,Object>(); m.put("id",BuiltInRegistries.ENTITY_TYPE.getId(e)); m.put("name",BuiltInRegistries.ENTITY_TYPE.getKey(e).toString()); m.put("category",e.getCategory().getName()); m.put("width",d.width()); m.put("height",d.height()); m.put("eye_height",d.eyeHeight()); m.put("fire_immune",e.fireImmune()); m.put("tracking_range",e.clientTrackingRange()); m.put("update_interval",e.updateInterval()); m.put("summonable",e.canSummon());
   if(net.minecraft.world.entity.ai.attributes.DefaultAttributes.hasSupplier(e)) {
    @SuppressWarnings("unchecked") var living=(net.minecraft.world.entity.EntityType<? extends net.minecraft.world.entity.LivingEntity>)e;
    var supplier=net.minecraft.world.entity.ai.attributes.DefaultAttributes.getSupplier(living); var attributes=new TreeMap<String,Double>();
    for(var a:BuiltInRegistries.ATTRIBUTE.listElements().toList()) if(supplier.hasAttribute(a)) attributes.put(a.getRegisteredName(),supplier.getBaseValue(a)); m.put("attributes",attributes);
   } rows.add(m); } write(out,"entities",rows);
  for(var registry:List.of(BuiltInRegistries.FLUID,BuiltInRegistries.SOUND_EVENT,BuiltInRegistries.PARTICLE_TYPE,BuiltInRegistries.MOB_EFFECT)) write(out,registry.key().identifier().getPath(),registry.keySet().stream().map(Object::toString).sorted().toList());
  var biomes=new TreeMap<String,Object>();
  for(var b:stem.registries().compositeAccess().lookupOrThrow(net.minecraft.core.registries.Registries.BIOME).entrySet()) biomes.put(b.getKey().identifier().toString(),net.minecraft.world.level.biome.Biome.DIRECT_CODEC.encodeStart(ops,b.getValue()).getOrThrow());
  write(out,"enchantments",stem.registries().compositeAccess().lookupOrThrow(net.minecraft.core.registries.Registries.ENCHANTMENT).keySet().stream().map(Object::toString).sorted().toList());
  write(out,"biomes",biomes); stem.close();
 }
}
