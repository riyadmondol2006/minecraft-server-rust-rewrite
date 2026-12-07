package mcrs.accel.light;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.IdentityHashMap;
import java.util.List;
import java.util.Map;
import net.minecraft.core.Direction;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Blocks;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.lighting.LightEngine;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.shapes.Shapes;
import net.minecraft.world.phys.shapes.VoxelShape;

/**
 * The light properties of every block state of this server, computed with vanilla's own code
 * (so blocks added or changed by mods propagate exactly as on the Java path): dampening,
 * emission, {@code LightEngine.isEmptyShape}, {@code useShapeForLightOcclusion}, the face shape
 * {@code LightEngine.getOcclusionShape(state, dir)} per direction (interned; id 0 = empty) and
 * {@code Shapes.faceShapeOccludes} for every pair of faces.
 */
final class LightTable {
    final int[] props;
    final int[] faces;
    final byte[] occludes;
    final int faceCount;
    final int bedrock;
    final int air;

    private static LightTable instance;

    private LightTable(int[] props, int[] faces, byte[] occludes, int faceCount, int bedrock, int air) {
        this.props = props;
        this.faces = faces;
        this.occludes = occludes;
        this.faceCount = faceCount;
        this.bedrock = bedrock;
        this.air = air;
    }

    static synchronized LightTable get() {
        if (instance == null) instance = build();
        return instance;
    }

    private static LightTable build() {
        int n = Block.BLOCK_STATE_REGISTRY.size();
        if (n <= 0 || n > 65536) throw new IllegalStateException(n + " block states (the native mirror stores 16-bit ids)");
        int[] props = new int[n];
        int[] faces = new int[n * 6];
        Map<VoxelShape, Integer> byIdentity = new IdentityHashMap<>();
        Map<List<AABB>, Integer> byGeometry = new HashMap<>();
        List<VoxelShape> shapes = new ArrayList<>();
        intern(Shapes.empty(), byIdentity, byGeometry, shapes);
        Direction[] dirs = Direction.values();
        for (int id = 0; id < n; id++) {
            BlockState s = Block.BLOCK_STATE_REGISTRY.byId(id);
            if (s == null) throw new IllegalStateException("block state registry has no id " + id);
            int damp = s.getLightDampening();
            int emit = s.getLightEmission();
            if (damp < 0 || damp > 15 || emit < 0 || emit > 15) throw new IllegalStateException(s + ": dampening " + damp + ", emission " + emit);
            boolean useShape = s.useShapeForLightOcclusion();
            boolean emptyShape = !(s.canOcclude() && useShape); // vanilla LightEngine.isEmptyShape
            props[id] = damp | emit << 4 | (emptyShape ? 1 << 8 : 0) | (useShape ? 1 << 9 : 0);
            for (int d = 0; d < 6; d++) {
                faces[id * 6 + d] = intern(LightEngine.getOcclusionShape(s, dirs[d]), byIdentity, byGeometry, shapes);
            }
        }
        int f = shapes.size();
        byte[] occludes = new byte[f * f];
        for (int a = 0; a < f; a++) {
            for (int b = 0; b < f; b++) {
                occludes[a * f + b] = (byte) (Shapes.faceShapeOccludes(shapes.get(a), shapes.get(b)) ? 1 : 0);
            }
        }
        int air = Block.BLOCK_STATE_REGISTRY.getId(Blocks.AIR.defaultBlockState());
        int bedrock = Block.BLOCK_STATE_REGISTRY.getId(Blocks.BEDROCK.defaultBlockState());
        // the native chunk mirror reads unset positions (outside the build height) as id 0
        if (air != 0 || props[0] != (1 << 8)) throw new IllegalStateException("block state 0 is not air (" + Block.BLOCK_STATE_REGISTRY.byId(0) + ")");
        return new LightTable(props, faces, occludes, f, bedrock, air);
    }

    private static int intern(VoxelShape shape, Map<VoxelShape, Integer> byIdentity, Map<List<AABB>, Integer> byGeometry, List<VoxelShape> shapes) {
        Integer id = byIdentity.get(shape);
        if (id != null) return id;
        List<AABB> key = shape.toAabbs();
        id = byGeometry.get(key);
        if (id == null) {
            id = shapes.size();
            shapes.add(shape);
            byGeometry.put(key, id);
        }
        byIdentity.put(shape, id);
        return id;
    }
}
