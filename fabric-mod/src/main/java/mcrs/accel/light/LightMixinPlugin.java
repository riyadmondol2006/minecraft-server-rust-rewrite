package mcrs.accel.light;

import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;
import org.objectweb.asm.tree.AbstractInsnNode;
import org.objectweb.asm.tree.ClassNode;
import org.objectweb.asm.tree.MethodInsnNode;
import org.objectweb.asm.tree.MethodNode;
import org.spongepowered.asm.mixin.extensibility.IMixinConfigPlugin;
import org.spongepowered.asm.mixin.extensibility.IMixinInfo;

/**
 * Applies the packet-audit mixin only for verification runs, and records which hooks really got
 * injected: the mixin config is not required (a conflicting mod must not crash the server), so
 * acceleration starts only if every hook it relies on is present.
 */
public final class LightMixinPlugin implements IMixinConfigPlugin {
    /** Mixin simple name -> {target method, handler, target method, handler, ...}. */
    private static final Map<String, String[]> HOOKS = Map.of(
            "LevelLightEngineMixin", new String[] {"runLightUpdates", "mcrs$runNative"},
            "ThreadedLevelLightEngineMixin", new String[] {"<init>", "mcrs$attach"},
            "LayerLightSectionStorageMixin", new String[] {"setLightEnabled", "mcrs$logLightOn"},
            "LevelChunkMixin", new String[] {"setBlockState", "mcrs$recordLightChange"},
            "ProtoChunkMixin", new String[] {"setBlockState", "mcrs$recordLightChange", "setBlockState", "mcrs$recordEarlyWrite"},
            "ChunkAccessMixin", new String[] {"initializeLightSources", "mcrs$sourcesRecomputed"});
    /** Classes whose loading applies the hooks above. */
    private static final List<String> TARGETS = List.of(
            "net.minecraft.world.level.lighting.LevelLightEngine",
            "net.minecraft.server.level.ThreadedLevelLightEngine",
            "net.minecraft.world.level.lighting.LayerLightSectionStorage",
            "net.minecraft.world.level.lighting.ChunkSkyLightSources",
            "net.minecraft.world.level.chunk.ChunkAccess",
            "net.minecraft.world.level.chunk.LevelChunk",
            "net.minecraft.world.level.chunk.ProtoChunk");
    private static final Set<String> APPLIED = ConcurrentHashMap.newKeySet();

    /** Null if every hook is in place, else the missing ones. */
    static String missingHooks() {
        for (String c : TARGETS) {
            try {
                Class.forName(c, false, LightMixinPlugin.class.getClassLoader());
            } catch (ClassNotFoundException e) {
                return "class " + c + " not found";
            }
        }
        List<String> missing = new ArrayList<>();
        HOOKS.forEach((mixin, hooks) -> {
            for (int i = 0; i < hooks.length; i += 2) {
                if (!APPLIED.contains(mixin + "#" + hooks[i + 1])) missing.add(mixin + " -> " + hooks[i] + " (" + hooks[i + 1] + ")");
            }
        });
        try {
            if (!PendingChanges.class.isAssignableFrom(Class.forName("net.minecraft.world.level.lighting.ChunkSkyLightSources"))) missing.add("ChunkSkyLightSourcesMixin");
        } catch (ClassNotFoundException e) {
            missing.add("ChunkSkyLightSources");
        }
        return missing.isEmpty() ? null : String.join(", ", missing);
    }

    @Override
    public void onLoad(String mixinPackage) {}

    @Override
    public String getRefMapperConfig() {
        return null;
    }

    @Override
    public boolean shouldApplyMixin(String targetClassName, String mixinClassName) {
        if (mixinClassName.endsWith(".audit.ChunkHolderAuditMixin")) return System.getProperty("mcrs.accel.light.packetEvents") != null;
        return true;
    }

    @Override
    public void acceptTargets(Set<String> myTargets, Set<String> otherTargets) {}

    @Override
    public List<String> getMixins() {
        return null;
    }

    @Override
    public void preApply(String targetClassName, ClassNode targetClass, String mixinClassName, IMixinInfo mixinInfo) {}

    @Override
    public void postApply(String targetClassName, ClassNode targetClass, String mixinClassName, IMixinInfo mixinInfo) {
        String simple = mixinClassName.substring(mixinClassName.lastIndexOf('.') + 1);
        String[] hooks = HOOKS.get(simple);
        if (hooks == null) return;
        for (int i = 0; i < hooks.length; i += 2) {
            for (MethodNode m : targetClass.methods) {
                if (!m.name.equals(hooks[i])) continue;
                for (AbstractInsnNode insn = m.instructions.getFirst(); insn != null; insn = insn.getNext()) {
                    if (insn instanceof MethodInsnNode call && call.owner.equals(targetClass.name) && call.name.contains(hooks[i + 1])) {
                        APPLIED.add(simple + "#" + hooks[i + 1]);
                    }
                }
            }
        }
    }
}
