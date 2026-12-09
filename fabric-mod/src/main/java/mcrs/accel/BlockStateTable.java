package mcrs.accel;

import java.util.ArrayList;
import java.util.Comparator;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.block.state.properties.Property;

/**
 * mcrs (vanilla 26.3) block-state id to the running server's {@link BlockState}. Raw ids differ as
 * soon as mods add blocks, so the mapping goes through canonical text keys
 * ({@code ns:block[k=v,...]}, properties sorted by name) built on both sides.
 */
public final class BlockStateTable {
    private final BlockState[] rustToJava;
    private final it.unimi.dsi.fastutil.objects.Reference2IntOpenHashMap<BlockState> javaToRust = new it.unimi.dsi.fastutil.objects.Reference2IntOpenHashMap<>();
    private final int missing;

    private BlockStateTable(BlockState[] rustToJava, int missing) {
        this.rustToJava = rustToJava;
        this.missing = missing;
        javaToRust.defaultReturnValue(-1);
        for (int i = 0; i < rustToJava.length; i++) {
            if (rustToJava[i] != null) javaToRust.put(rustToJava[i], i);
        }
    }

    public static String key(BlockState state) {
        StringBuilder sb = new StringBuilder(64).append(BuiltInRegistries.BLOCK.getKey(state.getBlock()));
        List<Property<?>> props = new ArrayList<>(state.getProperties());
        if (props.isEmpty()) return sb.toString();
        props.sort(Comparator.comparing(Property::getName));
        sb.append('[');
        for (int i = 0; i < props.size(); i++) {
            if (i > 0) sb.append(',');
            Property<?> p = props.get(i);
            sb.append(p.getName()).append('=').append(valueName(p, state));
        }
        return sb.append(']').toString();
    }

    private static <T extends Comparable<T>> String valueName(Property<T> p, BlockState state) {
        return p.getName(state.getValue(p));
    }

    public static BlockStateTable build(String[] rustKeys) {
        Map<String, BlockState> java = new HashMap<>(rustKeys.length * 2);
        for (BlockState s : Block.BLOCK_STATE_REGISTRY) {
            java.put(key(s), s);
        }
        BlockState[] table = new BlockState[rustKeys.length];
        int missing = 0;
        for (int i = 0; i < rustKeys.length; i++) {
            table[i] = java.get(rustKeys[i]);
            if (table[i] == null) missing++;
        }
        return new BlockStateTable(table, missing);
    }

    /** The mcrs id of a server state, or -1 (modded states have none). */
    public int idOf(BlockState state) {
        return javaToRust.getInt(state);
    }

    /** The server state for mcrs id {@code id}, or null if this server has no such state. */
    public BlockState get(long id) {
        return id >= 0 && id < rustToJava.length ? rustToJava[(int) id] : null;
    }

    public int size() {
        return rustToJava.length;
    }

    public int missing() {
        return missing;
    }
}
