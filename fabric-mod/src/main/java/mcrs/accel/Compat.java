package mcrs.accel;

import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;
import java.util.TreeMap;
import java.util.TreeSet;
import net.fabricmc.loader.api.FabricLoader;
import net.fabricmc.loader.api.ModContainer;
import org.objectweb.asm.AnnotationVisitor;
import org.objectweb.asm.ClassReader;
import org.objectweb.asm.ClassVisitor;
import org.objectweb.asm.Opcodes;
import org.objectweb.asm.Type;

/**
 * Which other mods modify the vanilla code the native terrain path replaces. Their mixins would
 * not apply to the native path, so terrain could silently differ from what those mods produce on
 * the Java path; such mods disable terrain acceleration unless they are known to keep vanilla
 * parity (or the user trusts them in the config).
 */
public final class Compat {
    /** Classes (exact) and packages (ending in '.') whose behaviour the native terrain path reproduces. */
    private static final List<String> WATCHED = List.of(
            "net.minecraft.world.level.levelgen.NoiseBasedChunkGenerator",
            "net.minecraft.world.level.levelgen.NoiseChunk",
            "net.minecraft.world.level.levelgen.Aquifer",
            "net.minecraft.world.level.levelgen.Beardifier",
            "net.minecraft.world.level.levelgen.RandomState",
            "net.minecraft.world.level.levelgen.NoiseRouter",
            "net.minecraft.world.level.levelgen.NoiseSettings",
            "net.minecraft.world.level.levelgen.NoiseGeneratorSettings",
            "net.minecraft.world.level.levelgen.DensityFunctions",
            "net.minecraft.world.level.levelgen.Heightmap",
            "net.minecraft.world.level.levelgen.WorldgenRandom",
            "net.minecraft.world.level.levelgen.LegacyRandomSource",
            "net.minecraft.world.level.levelgen.XoroshiroRandomSource",
            "net.minecraft.world.level.levelgen.Xoroshiro128PlusPlus",
            "net.minecraft.world.level.levelgen.RandomSupport",
            "net.minecraft.world.level.levelgen.densityfunction.",
            "net.minecraft.world.level.levelgen.synth.",
            "net.minecraft.world.level.levelgen.material.",
            "net.minecraft.world.level.levelgen.carver.",
            "net.minecraft.world.level.biome.Climate",
            "net.minecraft.world.level.biome.MultiNoiseBiomeSource",
            "net.minecraft.world.level.biome.TheEndBiomeSource",
            "net.minecraft.world.level.biome.FixedBiomeSource",
            "net.minecraft.world.level.biome.BiomeManager",
            "net.minecraft.world.level.chunk.CarvingMask");

    /** Biome-step code the native biome path replaces in addition to {@link #WATCHED} (affects biomes only). */
    private static final List<String> WATCHED_BIOMES = List.of(
            "net.minecraft.world.level.chunk.ChunkGenerator",
            "net.minecraft.world.level.biome.BiomeSource");

    /** Decoration code the native feature path replaces (affects features only). */
    private static final List<String> WATCHED_FEATURES = List.of(
            "net.minecraft.world.level.chunk.ChunkGenerator",
            "net.minecraft.server.level.WorldGenRegion",
            "net.minecraft.world.level.levelgen.feature.",
            "net.minecraft.world.level.levelgen.placement.",
            "net.minecraft.world.level.levelgen.structure.templatesystem.",
            "net.minecraft.world.level.block.",
            "net.minecraft.world.level.levelgen.blockpredicates.",
            "net.minecraft.world.level.levelgen.heightproviders.",
            "net.minecraft.world.level.biome.Biome");

    /** Light-engine code whose propagation the native light path replaces (affects lighting only). */
    private static final List<String> WATCHED_LIGHT = List.of(
            "net.minecraft.world.level.lighting.",
            "net.minecraft.server.level.ThreadedLevelLightEngine",
            "net.minecraft.world.level.chunk.DataLayer");

    /** Light-engine replacements (Starlight descendants) and a chunk system lighting is not tested with. */
    private static final List<String> LIGHT_CONFLICTS = List.of("scalablelux", "starlight", "moonrise", "phosphor", "c2me-rewrites-chunk-system");

    /** Mods that replace the same code with their own implementation: never combined. */
    private static final Set<String> CONFLICTS = Set.of("noisium", "faster-random", "fasterrandom");

    /** Mods whose mixins in watched classes are documented to keep vanilla-identical output. */
    private static boolean knownParity(String modId) {
        return modId.equals("mcrs_accel")
                || modId.equals("lithium")
                || modId.equals("moonrise")
                || modId.equals("ferritecore")
                || modId.equals("modernfix")
                || modId.equals("c2me") || modId.startsWith("c2me-")
                || modId.equals("fabric-api") || modId.startsWith("fabric-");
    }

    /**
     * Mod id -> watched classes it has mixins in, read statically from every mod (incl. nested
     * jar-in-jar mods): fabric.mod.json -> mixin config JSON -> each mixin class's {@code @Mixin}
     * targets (ASM). Independent of Mixin's runtime bookkeeping; a mixin a config plugin would skip
     * is still reported (conservative).
     */
    public static Map<String, Set<String>> watchedMixins() {
        return watchedMixins(WATCHED);
    }

    /** Like {@link #watchedMixins()} for another list of watched classes / packages. */
    static Map<String, Set<String>> watchedMixins(List<String> watched) {
        Map<String, Set<String>> out = new TreeMap<>();
        boolean debug = Boolean.getBoolean("mcrs.accel.debugCompat");
        int mods = 0, mixinClasses = 0;
        for (ModContainer mod : FabricLoader.getInstance().getAllMods()) {
            String id = mod.getMetadata().getId();
            for (Path root : mod.getRootPaths()) {
                Path fmj = root.resolve("fabric.mod.json");
                if (!Files.isRegularFile(fmj)) continue;
                JsonElement configs;
                try {
                    configs = JsonParser.parseString(Files.readString(fmj, StandardCharsets.UTF_8)).getAsJsonObject().get("mixins");
                } catch (IOException | RuntimeException e) {
                    continue;
                }
                if (configs == null || !configs.isJsonArray()) continue;
                mods++;
                for (JsonElement e : configs.getAsJsonArray()) {
                    String cfg = e.isJsonPrimitive() ? e.getAsString()
                            : e.isJsonObject() && e.getAsJsonObject().has("config") ? e.getAsJsonObject().get("config").getAsString() : null;
                    if (cfg == null) continue;
                    try {
                        JsonObject c = JsonParser.parseString(Files.readString(root.resolve(cfg), StandardCharsets.UTF_8)).getAsJsonObject();
                        String pkg = c.has("package") ? c.get("package").getAsString() : "";
                        for (String key : new String[] {"mixins", "server", "client"}) {
                            if (!c.has(key) || !c.get(key).isJsonArray()) continue;
                            for (JsonElement m : c.getAsJsonArray(key)) {
                                Path cls = root.resolve((pkg.isEmpty() ? "" : pkg + ".").replace('.', '/') + m.getAsString().replace('.', '/') + ".class");
                                if (!Files.isRegularFile(cls)) continue;
                                mixinClasses++;
                                for (String t : mixinTargets(Files.readAllBytes(cls))) {
                                    if (isWatched(watched, t)) out.computeIfAbsent(id, k -> new TreeSet<>()).add(t);
                                }
                            }
                        }
                    } catch (IOException | RuntimeException ex) {
                        if (debug) McrsAccel.LOG.info("[mcrs-accel] compat scan: cannot read {} of {}: {}", cfg, id, ex.toString());
                    }
                }
            }
        }
        if (debug) McrsAccel.LOG.info("[mcrs-accel] compat scan: {} mods with mixins, {} mixin classes, watched targets {}", mods, mixinClasses, out);
        return out;
    }

    /** Class names in the {@code @Mixin(value = ..., targets = ...)} annotation of a mixin class. */
    static List<String> mixinTargets(byte[] classFile) {
        List<String> out = new ArrayList<>();
        new ClassReader(classFile).accept(new ClassVisitor(Opcodes.ASM9) {
            @Override
            public AnnotationVisitor visitAnnotation(String descriptor, boolean visible) {
                if (!"Lorg/spongepowered/asm/mixin/Mixin;".equals(descriptor)) return null;
                return new AnnotationVisitor(Opcodes.ASM9) {
                    @Override
                    public AnnotationVisitor visitArray(String name) {
                        return new AnnotationVisitor(Opcodes.ASM9) {
                            @Override
                            public void visit(String n, Object value) {
                                if (value instanceof Type t) out.add(t.getClassName());
                                else if (value instanceof String str) out.add(str.replace('/', '.'));
                            }
                        };
                    }
                };
            }
        }, ClassReader.SKIP_CODE | ClassReader.SKIP_DEBUG | ClassReader.SKIP_FRAMES);
        return out;
    }

    static boolean isWatched(String cls) {
        return isWatched(WATCHED, cls);
    }

    static boolean isWatched(List<String> watched, String cls) {
        for (String w : watched) {
            if (w.endsWith(".") ? cls.startsWith(w) : (cls.equals(w) || cls.startsWith(w + "$"))) return true;
        }
        return false;
    }

    /** Null if terrain acceleration may run, else the reason it must not. */
    public static String terrainBlocker(AccelConfig config) {
        FabricLoader loader = FabricLoader.getInstance();
        for (String id : CONFLICTS) {
            if (loader.isModLoaded(id)) return "conflicting mod '" + id + "' replaces the same terrain code";
        }
        StringBuilder untrusted = new StringBuilder();
        for (Map.Entry<String, Set<String>> e : watchedMixins().entrySet()) {
            String mod = e.getKey();
            if (knownParity(mod.toLowerCase(Locale.ROOT)) || config.trustedMods.contains(mod)) {
                if (!mod.equals("mcrs_accel")) {
                    McrsAccel.LOG.info("[mcrs-accel] mod '{}' modifies {} worldgen class(es) and is trusted to keep vanilla output", mod, e.getValue().size());
                }
                continue;
            }
            if (!untrusted.isEmpty()) untrusted.append("; ");
            untrusted.append(mod).append(" -> ").append(String.join(", ", e.getValue()));
        }
        if (!untrusted.isEmpty()) {
            return "mods modify vanilla terrain code the native path replaces (" + untrusted
                    + "); add their ids to \"trustedMods\" in config/mcrs-accel.json if they keep vanilla output";
        }
        return null;
    }

    /** Null if the biome step may run natively (beyond {@link #terrainBlocker}), else the reason it must not. */
    public static String biomeBlocker(AccelConfig config) {
        StringBuilder untrusted = new StringBuilder();
        for (Map.Entry<String, Set<String>> e : watchedMixins(WATCHED_BIOMES).entrySet()) {
            String mod = e.getKey();
            if (knownParity(mod.toLowerCase(Locale.ROOT)) || config.trustedMods.contains(mod)) continue;
            if (!untrusted.isEmpty()) untrusted.append("; ");
            untrusted.append(mod).append(" -> ").append(String.join(", ", e.getValue()));
        }
        if (!untrusted.isEmpty()) {
            return "mods modify vanilla biome-step code the native path replaces (" + untrusted
                    + "); add their ids to \"trustedMods\" in config/mcrs-accel.json if they keep vanilla output";
        }
        return null;
    }

    /** Null if decoration may run natively (beyond {@link #terrainBlocker}), else the reason it must not. */
    public static String featureBlocker(AccelConfig config) {
        StringBuilder untrusted = new StringBuilder();
        for (Map.Entry<String, Set<String>> e : watchedMixins(WATCHED_FEATURES).entrySet()) {
            String mod = e.getKey();
            if (knownParity(mod.toLowerCase(Locale.ROOT)) || config.trustedMods.contains(mod)) continue;
            if (!untrusted.isEmpty()) untrusted.append("; ");
            untrusted.append(mod).append(" -> ").append(String.join(", ", e.getValue()));
        }
        if (!untrusted.isEmpty()) {
            return "mods modify vanilla decoration or block code the native path replaces (" + untrusted
                    + "); add their ids to \"trustedMods\" in config/mcrs-accel.json if they keep vanilla output";
        }
        return null;
    }

    /**
     * Null if light propagation may run natively, else the reason it must not. Only lighting is
     * affected: terrain acceleration does not depend on the light engine.
     */
    public static String lightBlocker(AccelConfig config) {
        FabricLoader loader = FabricLoader.getInstance();
        for (String id : LIGHT_CONFLICTS) {
            if (loader.isModLoaded(id)) return "mod '" + id + "' replaces or reschedules vanilla's light engine";
        }
        StringBuilder untrusted = new StringBuilder();
        for (Map.Entry<String, Set<String>> e : watchedMixins(WATCHED_LIGHT).entrySet()) {
            String mod = e.getKey();
            if (mod.equals("mcrs_accel") || config.lightTrustedMods.contains(mod)) continue;
            if (!untrusted.isEmpty()) untrusted.append("; ");
            untrusted.append(mod).append(" -> ").append(String.join(", ", e.getValue()));
        }
        if (!untrusted.isEmpty()) {
            return "mods modify vanilla light-engine code (" + untrusted
                    + "); add their ids to \"lightTrustedMods\" in config/mcrs-accel.json if they keep vanilla behaviour";
        }
        return null;
    }
}
