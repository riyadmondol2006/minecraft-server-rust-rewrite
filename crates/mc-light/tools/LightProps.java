// Oracle for mc-light (dev only, run by tools/make_reference.sh): per-state light properties and face occlusion.
// Output (stdout-free, writes files into the cwd):
//   light_props.tsv : id \t use_shape \t can_occlude \t dampening \t emission \t empty_shape \t face0..face5 (face ids)
//   faces.tsv       : face id \t aabbs (minx,miny,minz,maxx,maxy,maxz;...)
//   occludes.tsv    : dir \t faceA \t faceB \t 0/1   (Shapes.faceShapeOccludes(faceA, faceB)) for every pair
//                     of faces that occur as from-face in dir and to-face in dir.opposite
import java.io.*;
import java.nio.file.*;
import java.util.*;
import net.minecraft.SharedConstants;
import net.minecraft.core.Direction;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.lighting.LightEngine;
import net.minecraft.world.phys.AABB;
import net.minecraft.world.phys.shapes.Shapes;
import net.minecraft.world.phys.shapes.VoxelShape;

public class LightProps {
    static String key(VoxelShape s) {
        StringBuilder b = new StringBuilder();
        for (AABB a : s.toAabbs()) {
            if (b.length() > 0) b.append(';');
            b.append(a.minX).append(',').append(a.minY).append(',').append(a.minZ).append(',')
             .append(a.maxX).append(',').append(a.maxY).append(',').append(a.maxZ);
        }
        return b.toString();
    }

    public static void main(String[] args) throws Exception {
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        Map<String, Integer> faceIds = new LinkedHashMap<>();
        List<VoxelShape> faces = new ArrayList<>();
        // per direction: set of face ids used as LightEngine.getOcclusionShape(state, dir)
        List<Set<Integer>> perDir = new ArrayList<>();
        for (int i = 0; i < 6; i++) perDir.add(new TreeSet<>());
        try (PrintWriter p = new PrintWriter(Files.newBufferedWriter(Path.of("light_props.tsv")))) {
            for (BlockState s : Block.BLOCK_STATE_REGISTRY) {
                int id = Block.getId(s);
                boolean emptyShape = !(s.canOcclude() && s.useShapeForLightOcclusion());
                StringBuilder row = new StringBuilder();
                row.append(id).append('\t').append(s.useShapeForLightOcclusion() ? 1 : 0).append('\t')
                   .append(s.canOcclude() ? 1 : 0).append('\t').append(s.getLightDampening()).append('\t')
                   .append(s.getLightEmission()).append('\t').append(emptyShape ? 1 : 0);
                for (Direction d : Direction.values()) {
                    VoxelShape f = LightEngine.getOcclusionShape(s, d);
                    String k = (f == Shapes.block() ? "B:" : f.isEmpty() ? "E:" : "S:") + key(f);
                    Integer fid = faceIds.get(k);
                    if (fid == null) {
                        fid = faces.size();
                        faceIds.put(k, fid);
                        faces.add(f);
                    }
                    perDir.get(d.ordinal()).add(fid);
                    row.append('\t').append(fid);
                }
                p.println(row);
            }
        }
        try (PrintWriter p = new PrintWriter(Files.newBufferedWriter(Path.of("faces.tsv")))) {
            int i = 0;
            for (String k : faceIds.keySet()) p.println(i++ + "\t" + k);
        }
        try (PrintWriter p = new PrintWriter(Files.newBufferedWriter(Path.of("occludes.tsv")))) {
            for (Direction d : Direction.values()) {
                for (int a : perDir.get(d.ordinal())) {
                    for (int b : perDir.get(d.getOpposite().ordinal())) {
                        boolean r = Shapes.faceShapeOccludes(faces.get(a), faces.get(b));
                        p.println(d.ordinal() + "\t" + a + "\t" + b + "\t" + (r ? 1 : 0));
                    }
                }
            }
        }
        System.exit(0);
    }
}
