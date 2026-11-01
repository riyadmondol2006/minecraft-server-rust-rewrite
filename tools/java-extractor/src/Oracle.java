import java.nio.file.*;
import java.util.*;
import java.net.Proxy;
import java.util.concurrent.*;
import net.minecraft.server.*;
import net.minecraft.server.dedicated.*;
import net.minecraft.server.notifications.NotificationManager;
import net.minecraft.server.packs.repository.*;
import net.minecraft.world.level.storage.*;
import net.minecraft.world.level.chunk.*;
import net.minecraft.world.level.chunk.status.ChunkStatus;
import net.minecraft.world.level.block.Block;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.*;
import net.minecraft.nbt.*;
import net.minecraft.util.datafix.DataFixers;
import com.mojang.authlib.services.MinecraftServicesDiscoveryService;

final class Oracle {
 static Object invokeMain(String name,Object... args) {
  try { var m=Arrays.stream(Main.class.getDeclaredMethods()).filter(x->x.getName().equals(name)).findFirst().orElseThrow(); m.setAccessible(true); return m.invoke(null,args); }
  catch(Exception e) { throw new RuntimeException(e); }
 }
 static void run(String command) throws Exception {
  String status=Extractor.opt("status","full");
  if(command.equals("worldgen") && !Set.of("biomes","terrain","features","full").contains(status)) throw new IllegalArgumentException("unimplemented: 26.3 merges noise/surface/carvers into terrain; request --status terrain");
  // Main's configuration/world supplier keeps pack selection and seed parsing identical to vanilla.
  String seed=Extractor.opt("seed","0");
  var props=new Properties();
  // Port comes from MCRS_ORACLE_PORT (run.sh) so difftest.sh can pass identical CLI options to Java and Rust.
  int port=Integer.getInteger("mcrs.oraclePort",25620); if(port<1||port>65535) throw new IllegalArgumentException("invalid MCRS_ORACLE_PORT");
  props.setProperty("online-mode","false"); props.setProperty("server-port",Integer.toString(port)); props.setProperty("server-ip","127.0.0.1");
  props.setProperty("level-seed",seed); props.setProperty("view-distance","2"); props.setProperty("simulation-distance","2");
  props.setProperty("management-server-enabled","false");
  // Export runs inside initServer on the server thread; vanilla's 60 s watchdog would kill long ranges.
  props.setProperty("max-tick-time","-1");
  try(var writer=Files.newOutputStream(Path.of("server.properties"))) {props.store(writer,"Oracle");}
  var settings=new DedicatedServerSettings(Path.of("server.properties"));
  var access=LevelStorageSource.createDefault(Path.of(".")).validateAndCreateAccess("world");
  if(Extractor.args.containsKey("datapack")) { var source=Extractor.path("datapack",""); var dest=Path.of("world/datapacks/oracle"); try(var paths=Files.walk(source)) { for(var p:paths.toList()) { var t=dest.resolve(source.relativize(p)); if(Files.isDirectory(p)) Files.createDirectories(t); else Files.copy(p,t); } } }
  var packs=ServerPacksSource.createPackRepository(access);
  WorldStem stem=load(settings,packs);
  if(!command.equals("worldgen")) {
   var registries=stem.registries().compositeAccess();
   var dimension=registries.lookupOrThrow(Registries.LEVEL_STEM).getValue(Identifier.parse(Extractor.opt("dimension","minecraft:overworld")));
   if(dimension==null) throw new IllegalArgumentException("unknown dimension");
   var generator=dimension.generator();
   if(!(generator instanceof net.minecraft.world.level.levelgen.NoiseBasedChunkGenerator noise)) throw new IllegalArgumentException("sample requires a noise generator");
   var random=net.minecraft.world.level.levelgen.RandomState.create(registries.lookupOrThrow(Registries.NOISE),stem.worldDataAndGenSettings().genSettings().options().seed(),noise.generatorSettings().value());
   samples(registries,generator,random,command); stem.close(); access.close(); return;
  }
  // Skip spawn search for every status: it decorates chunks in scheduler order, making snapshots irreproducible.
  stem.worldDataAndGenSettings().data().overworldData().setInitialized(true);
  var notifications=new NotificationManager();
  var services=Services.create(MinecraftServicesDiscoveryService.create(Proxy.NO_PROXY),Path.of(".").toFile());
  var done=new CompletableFuture<Void>();
  var server=MinecraftServer.spin(thread->new DedicatedServer(thread,access,packs,stem,Optional.empty(),settings,DataFixers.getDataFixer(),services,null,notifications) {
   @Override protected boolean initServer() throws java.io.IOException {
    notifications.setServer(this);
    try {
     if(!super.initServer()) throw new IllegalStateException("server initialization failed");
     export(this,command,status); done.complete(null); }
    catch(Throwable e) { done.completeExceptionally(e); }
    finally { halt(false); }
    return true;
   }
  });
  // Hang guard only: scale with the requested area (FULL measured at ~0.5 s/chunk on 4 cores).
  long area=((long)Extractor.number("x1",Extractor.number("x0",0))-Extractor.number("x0",0)+3)*((long)Extractor.number("z1",Extractor.number("z0",0))-Extractor.number("z0",0)+3);
  try { done.get(15+Math.max(0,area)*3/60,TimeUnit.MINUTES); } finally { server.halt(true); }
 }
 static WorldStem load(DedicatedServerSettings settings,PackRepository packs) throws Exception {
  var config=(WorldLoader.InitConfig)invokeMain("loadOrCreateConfig",settings.getProperties(),null,false,packs);
  return WorldLoader.load(config,ctx->{
   @SuppressWarnings("unchecked") var result=(WorldLoader.DataLoadOutput<LevelDataAndDimensions.WorldDataAndGenSettings>)invokeMain("createNewWorldData",settings,ctx,ctx.datapackDimensions().lookupOrThrow(Registries.LEVEL_STEM),false,false);
   return result;
  },WorldStem::new,ForkJoinPool.commonPool(),Runnable::run).get();
 }
 static void samples(net.minecraft.core.RegistryAccess registries, net.minecraft.world.level.chunk.ChunkGenerator generator, net.minecraft.world.level.levelgen.RandomState random, String command) throws Exception {

  if(command.equals("sample")) {
   String name=Extractor.opt("df","finalDensity"); Object df;
   try { df=((net.minecraft.world.level.levelgen.NoiseBasedChunkGenerator)generator).generatorSettings().value().noiseRouter().getClass().getMethod(name).invoke(((net.minecraft.world.level.levelgen.NoiseBasedChunkGenerator)generator).generatorSettings().value().noiseRouter()); }
   catch(NoSuchMethodException e) { df=registries.lookupOrThrow(Registries.DENSITY_FUNCTION).getValue(Identifier.parse(name)); }
   if(!(df instanceof net.minecraft.world.level.levelgen.densityfunction.DensityFunction density)) throw new IllegalArgumentException("unknown density function "+name);
   var result=new ArrayList<Double>(); for(String point:Extractor.opt("points","0,0,0").split(";")) { var v=point.split(","); result.add((double)random.sampleBlockValueUncached(density,Integer.parseInt(v[0]),Integer.parseInt(v[1]),Integer.parseInt(v[2]))); }
   Extractor.OUTPUT.println(Extractor.JSON.toJson(result)); return;
  }
  if(command.equals("biome")) {
   var result=new ArrayList<String>(); for(String point:Extractor.opt("quart-points","0,0,0").split(";")) { var v=point.split(","); result.add(generator.getBiomeSource().createUncachedResolver(random).getNoiseBiome(Integer.parseInt(v[0]),Integer.parseInt(v[1]),Integer.parseInt(v[2])).unwrapKey().orElseThrow().identifier().toString()); } Extractor.OUTPUT.println(Extractor.JSON.toJson(result)); return;
  }
 }
 static void export(MinecraftServer server,String command,String status) throws Exception {
  var key=ResourceKey.create(Registries.DIMENSION,Identifier.parse(Extractor.opt("dimension","minecraft:overworld")));
  var level=server.getLevel(key); if(level==null) throw new IllegalArgumentException("unknown dimension");
  int x0=Extractor.number("x0",0),x1=Extractor.number("x1",x0),z0=Extractor.number("z0",0),z1=Extractor.number("z1",z0);
  if(x1<x0||z1<z0||((long)x1-x0+1)*((long)z1-z0+1)>4096||Math.abs((long)x0)>1874999||Math.abs((long)x1)>1874999||Math.abs((long)z0)>1874999||Math.abs((long)z1)>1874999) throw new IllegalArgumentException("invalid range (maximum 4096 chunks)");
  var out=Extractor.path("out","run/extractor/dumps"); Files.createDirectories(out);
  // Never mix runs; stage files so a failed run leaves no c.*.nbt that looks complete.
  try(var existing=Files.list(out)) { if(existing.findAny().isPresent()) throw new IllegalArgumentException("--out must be empty or absent: "+out); }
  var staging=Files.createDirectory(out.resolve(".incomplete"));
  var target=ChunkStatus.byName(status);
  if(target==ChunkStatus.FULL) {
   // Vanilla decorates the 3x3 neighbours of a FULL request concurrently in scheduler order, and features overlap
   // across chunk borders, so FULL blocks differ between runs. Fix the order: decorate the range plus a one-chunk
   // margin one chunk at a time (z, then x) before promotion. Dumps are pre-postProcessGeneration and pre-tick.
   for(int z=z0-1;z<=z1+1;z++) for(int x=x0-1;x<=x1+1;x++) {
    var c=level.getChunkSource().getChunk(x,z,ChunkStatus.FEATURES,true);
    if(c.getPersistedStatus()!=ChunkStatus.FEATURES) throw new IllegalStateException("decoration order broken at "+x+","+z+": "+c.getPersistedStatus());
   }
  }
  for(int z=z0;z<=z1;z++) for(int x=x0;x<=x1;x++) {
   var chunk=level.getChunkSource().getChunk(x,z,target,true);
   // Refuse mislabeled snapshots if another generation dependency already advanced this chunk.
   if(chunk.getPersistedStatus()!=target) throw new IllegalStateException("requested "+target+" but chunk advanced to "+chunk.getPersistedStatus()+" at "+x+","+z);
   var root=new CompoundTag(); root.putInt("DataVersion",net.minecraft.SharedConstants.getCurrentVersion().dataVersion().version()); root.putString("Status",chunk.getPersistedStatus().getName()); root.putInt("xPos",x); root.putInt("zPos",z);
   var names=new ArrayList<String>(); var sections=new ListTag(); int index=0;
   for(var section:chunk.getSections()) {
    var tag=new CompoundTag(); tag.putByte("Y",(byte)(chunk.getMinSectionY()+index++)); int[] blocks=new int[4096],biomes=new int[64];
    for(int y=0;y<16;y++) for(int zz=0;zz<16;zz++) for(int xx=0;xx<16;xx++) blocks[(y*16+zz)*16+xx]=Block.getId(section.getBlockState(xx,y,zz));
    for(int y=0;y<4;y++) for(int zz=0;zz<4;zz++) for(int xx=0;xx<4;xx++) { String name=section.getNoiseBiome(xx,y,zz).unwrapKey().orElseThrow().identifier().toString(); int id=names.indexOf(name); if(id<0) {id=names.size(); names.add(name);} biomes[(y*4+zz)*4+xx]=id; }
    tag.putIntArray("block_states",blocks); tag.putIntArray("biomes",biomes); sections.add(tag);
   }
   root.put("sections",sections); var biomeNames=new ListTag(); for(String n:names) biomeNames.add(StringTag.valueOf(n)); root.put("biome_names",biomeNames);
   var maps=new CompoundTag(); for(var e:chunk.getHeightmaps()) { int[] values=new int[256]; for(int zz=0;zz<16;zz++) for(int xx=0;xx<16;xx++) values[zz*16+xx]=e.getValue().getFirstAvailable(xx,zz); maps.putIntArray(e.getKey().getSerializationKey(),values); } root.put("heightmaps",maps);
   try(var stream=new java.io.DataOutputStream(Files.newOutputStream(staging.resolve("c."+x+"."+z+".nbt")))) { NbtIo.write(root,stream); }
  }
  try(var done=Files.list(staging)) { for(var p:done.toList()) Files.move(p,out.resolve(p.getFileName())); }
  Files.delete(staging);
 }
}
