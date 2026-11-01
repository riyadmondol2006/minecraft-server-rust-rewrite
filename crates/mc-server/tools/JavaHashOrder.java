// Dev-only: prints java.util.HashSet / HashMap iteration orders of vanilla BlockPos keys for the
// unit tests in crates/mc-server/src/redstone/java.rs (run with the server jar on the classpath).
import java.util.*;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;

public class JavaHashOrder {
  public static void main(String[] a) {
    BlockPos p = new BlockPos(0, 64, 0);
    Set<BlockPos> s = new HashSet<>();
    s.add(p);
    for (Direction d : Direction.values()) s.add(p.relative(d));
    StringBuilder sb = new StringBuilder("wire:");
    for (BlockPos q : s) sb.append(" (").append(q.getX()).append(", ").append(q.getY()).append(", ").append(q.getZ()).append(")");
    System.out.println(sb);
    Map<BlockPos, Integer> m = new HashMap<>();
    for (int x = 0; x < 14; x++) m.put(new BlockPos(x, 70, -3), x);
    m.remove(new BlockPos(3, 70, -3));
    m.remove(new BlockPos(9, 70, -3));
    sb = new StringBuilder("line:");
    for (BlockPos q : m.keySet()) sb.append(" ").append(q.getX());
    System.out.println(sb);
  }
}
