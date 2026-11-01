import net.minecraft.SharedConstants;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.entity.ai.village.poi.*;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;

/** Prints `TYPE <id> <maxTickets> <validRange>` per POI type and `STATE <stateId> <poiType>` per block state with a POI. */
public class PoiDump {
  public static void main(String[] a) {
    SharedConstants.tryDetectVersion();
    Bootstrap.bootStrap();
    BuiltInRegistries.POINT_OF_INTEREST_TYPE.entrySet().forEach(e -> System.out.println("TYPE " + e.getKey().identifier() + " " + e.getValue().maxTickets() + " " + e.getValue().validRange()));
    int n = 0;
    for (BlockState s : Block.BLOCK_STATE_REGISTRY) {
      var t = PoiTypes.forState(s);
      if (t.isPresent()) {
        System.out.println("STATE " + Block.BLOCK_STATE_REGISTRY.getId(s) + " " + t.get().unwrapKey().get().identifier());
      }
      n++;
    }
    System.out.println("STATES " + n);
  }
}
