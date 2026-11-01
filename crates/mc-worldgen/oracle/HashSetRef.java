// Generates src/feature/testdata/hashset_ref.txt: java.util.HashSet iteration orders for a
// BlockPos-hashed record under treeify / resize / iterator-removal / remove sequences.
// Run: java oracle/HashSetRef.java > src/feature/testdata/hashset_ref.txt
import java.util.*;
public class HashSetRef {
    record P(int x, int y, int z) {
        @Override public int hashCode() { return (y + z * 31) * 31 + x; }
    }
    static void dump(String name, Set<P> s) {
        StringBuilder b = new StringBuilder(name).append(':');
        for (P p : s) b.append(' ').append(p.x).append(',').append(p.y).append(',').append(p.z);
        System.out.println(b);
    }
    public static void main(String[] a) {
        Set<P> s = new HashSet<>();
        for (int y = 0; y < 4; y++) for (int i = 0; i < 20; i++) s.add(new P(i, y, -i));
        dump("A", s);
        Iterator<P> it = s.iterator();
        for (int k = 0; k < 10; k++) { it.next(); it.remove(); it = s.iterator(); }
        dump("B", s);
        for (int i = 0; i < 30; i++) s.add(new P(i * 7 - 50, 5, 3 - i * 7));
        dump("C", s);
        for (int y = 0; y < 4; y++) for (int i = 0; i < 20; i += 3) s.remove(new P(i, y, -i));
        dump("D", s);
        Set<P> t = new HashSet<>();
        for (int x = -7; x <= 7; x++) for (int z = -7; z <= 7; z++) t.add(new P(x + 1000, 70 + ((x * z) & 3), z - 2000));
        dump("E", t);
        while (t.size() > 100) { Iterator<P> i2 = t.iterator(); i2.next(); i2.remove(); }
        for (int x = 0; x < 40; x++) t.add(new P(x, 64, -x));
        dump("F", t);
    }
}
