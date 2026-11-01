// Dev-only (agent A): dumps per-block-state `isPathfindable(LAND|WATER|AIR)` bits and per-block
// SoundType fall/step sounds, and per-entity-type properties (category, peaceful, spawn
// placement) from the user's 26.3 server jar for src/entity/generated.rs.
// Never shipped; production is pure Rust.
import java.io.*;
import java.nio.file.*;
import net.minecraft.SharedConstants;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.pathfinder.PathComputationType;
import net.minecraft.world.entity.EntityType;
import net.minecraft.world.entity.SpawnPlacements;
import net.minecraft.world.entity.SpawnPlacementTypes;
import net.minecraft.world.level.EmptyBlockGetter;
import net.minecraft.core.BlockPos;

public class EntityDump {
  public static void main(String[] a) throws Exception {
    SharedConstants.tryDetectVersion();
    Bootstrap.bootStrap();
    try (PrintWriter w = new PrintWriter(Files.newBufferedWriter(Paths.get(a[0])))) {
      // one line per state id: bits (1 land, 2 water, 4 air)
      w.println("STATES");
      int n = Block.BLOCK_STATE_REGISTRY.size();
      for (int i = 0; i < n; i++) {
        BlockState s = Block.BLOCK_STATE_REGISTRY.byId(i);
        int bits = 0;
        if (s.isPathfindable(PathComputationType.LAND)) bits |= 1;
        if (s.isPathfindable(PathComputationType.WATER)) bits |= 2;
        if (s.isPathfindable(PathComputationType.AIR)) bits |= 4;
        w.println(bits);
      }
      w.println("BLOCKS");
      for (Block b : BuiltInRegistries.BLOCK) {
        var t = b.defaultBlockState().getSoundType();
        w.println(BuiltInRegistries.BLOCK.getId(b) + " " + t.getFallSound().location() + " " + t.getStepSound().location() + " " + t.getVolume() + " " + t.getPitch());
      }
      // per state: index of the set of entity types for which isValidSpawn holds, + isSignalSource
      w.println("SPAWNMASKS");
      java.util.List<EntityType<?>> types = new java.util.ArrayList<>();
      for (EntityType<?> e : BuiltInRegistries.ENTITY_TYPE) types.add(e);
      java.util.Map<String, Integer> masks = new java.util.LinkedHashMap<>();
      int[] stateMask = new int[n];
      boolean[] signal = new boolean[n];
      for (int i = 0; i < n; i++) {
        BlockState s = Block.BLOCK_STATE_REGISTRY.byId(i);
        StringBuilder b = new StringBuilder();
        for (EntityType<?> t : types) b.append(s.isValidSpawn(EmptyBlockGetter.INSTANCE, BlockPos.ZERO, t) ? '1' : '0');
        String k = b.toString();
        Integer idx = masks.get(k);
        if (idx == null) { idx = masks.size(); masks.put(k, idx); }
        stateMask[i] = idx;
        signal[i] = s.isSignalSource();
      }
      for (String k : masks.keySet()) w.println(k);
      w.println("SPAWNSTATES");
      for (int i = 0; i < n; i++) w.println(stateMask[i] + " " + (signal[i] ? 1 : 0));
      w.println("ENTITIES");
      for (EntityType<?> e : BuiltInRegistries.ENTITY_TYPE) {
        var pt = SpawnPlacements.getPlacementType(e);
        String pts = pt == SpawnPlacementTypes.ON_GROUND ? "on_ground" : pt == SpawnPlacementTypes.IN_WATER ? "in_water" : pt == SpawnPlacementTypes.IN_LAVA ? "in_lava" : "no_restrictions";
        w.println(BuiltInRegistries.ENTITY_TYPE.getId(e) + " " + BuiltInRegistries.ENTITY_TYPE.getKey(e) + " " + e.getCategory().getName() + " " + e.fireImmune() + " " + e.canSpawnFarFromPlayer() + " " + e.isAllowedInPeaceful() + " " + e.clientTrackingRange() + " " + e.updateInterval() + " " + pts + " " + SpawnPlacements.getHeightmapType(e).getSerializedName());
      }
    }
  }
}
