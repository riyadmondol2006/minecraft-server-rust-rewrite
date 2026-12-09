package mcrs.accel;

import com.google.gson.Gson;
import com.google.gson.GsonBuilder;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.List;

/** {@code config/mcrs-accel.json}; missing keys take the defaults below, unknown keys are ignored. */
public final class AccelConfig {
    /** Master switch. */
    public boolean enabled = true;
    /** Run the {@code terrain} chunk status (noise + surface + carvers) natively. */
    public boolean terrain = true;
    /**
     * Run the {@code biomes} chunk status (climate sampling + biome lookup) natively; exact R-tree
     * ties between biomes, which vanilla decides with a per-thread "last result", stay vanilla.
     */
    public boolean biomes = true;
    /**
     * Run the {@code features} chunk status (placed features: ores, trees, vegetation, ...)
     * natively; the native write log is replayed through vanilla's region. Chunks referenced by
     * structures and anything the native path cannot reproduce stay vanilla. Off by default.
     */
    public boolean features = false;
    /**
     * Per dimension, also run the vanilla Java path on a scratch copy of the first N accelerated
     * chunks and compare everything terrain writes; any difference disables acceleration for that
     * dimension. 0 = off, -1 = every chunk (diagnostics; doubles the terrain cost).
     */
    public int verifyChunksPerDimension = 8;
    /**
     * After the first chunks, also verify every Nth chunk (0 = off). Keeps checking the native path
     * against the Java one in long runs and provides the same-thread vanilla timing for the
     * time-saved estimate; costs one extra vanilla terrain run per N chunks.
     */
    public int sampleEveryChunks = 256;
    /** On a verification mismatch, stop accelerating that dimension (the chunk always gets the vanilla result). */
    public boolean disableOnMismatch = true;
    /**
     * Where the native terrain task runs: "async" = vanilla's background executor (like vanilla's
     * own terrain task), "inline" = on the thread that requests the chunk (never the server
     * thread), "auto" = inline when C2ME's chunk system runs terrain inline itself, else async.
     */
    public String terrainExecutor = "auto";
    /** Disable a dimension after this many native errors (each error falls back to vanilla). */
    public int maxNativeErrors = 16;
    /** Log a one-line summary every N minutes while chunks are generated (0 = off). */
    public int statsLogMinutes = 5;
    /**
     * Mod ids allowed to have mixins in the classes the native path replaces (the native result is
     * then still used). Mods not listed here, nor in the built-in list of known vanilla-parity mods,
     * disable terrain acceleration and are named in the log.
     */
    public List<String> trustedMods = new ArrayList<>();
    /**
     * Run block and sky light propagation natively (opt-in). Light values, stored layers and light
     * packets stay identical to vanilla; mods that replace the light engine (ScalableLux,
     * Starlight, Moonrise, ...) turn this off automatically.
     */
    public boolean light = false;
    /** Mod ids allowed to have mixins in vanilla's lighting classes while {@link #light} is on. */
    public List<String> lightTrustedMods = new ArrayList<>();

    private static final Gson GSON = new GsonBuilder().setPrettyPrinting().disableHtmlEscaping().create();

    public static AccelConfig load(Path file) {
        AccelConfig def = new AccelConfig();
        try {
            if (Files.isRegularFile(file)) {
                String text = Files.readString(file, StandardCharsets.UTF_8);
                JsonObject o = JsonParser.parseString(text).getAsJsonObject();
                AccelConfig c = GSON.fromJson(o, AccelConfig.class);
                if (c.trustedMods == null) c.trustedMods = new ArrayList<>();
                if (c.lightTrustedMods == null) c.lightTrustedMods = new ArrayList<>();
                c.verifyChunksPerDimension = Math.max(-1, c.verifyChunksPerDimension);
                c.maxNativeErrors = Math.max(1, c.maxNativeErrors);
                c.sampleEveryChunks = Math.max(0, c.sampleEveryChunks);
                if (c.terrainExecutor == null || !java.util.Set.of("auto", "async", "inline").contains(c.terrainExecutor)) c.terrainExecutor = "auto";
                c.statsLogMinutes = Math.max(0, c.statsLogMinutes);
                c.save(file); // add keys introduced by newer versions
                return c;
            }
            def.save(file);
        } catch (IOException | RuntimeException e) {
            McrsAccel.LOG.warn("[mcrs-accel] could not read {} ({}); using defaults", file, e.toString());
        }
        return def;
    }

    void save(Path file) throws IOException {
        Files.createDirectories(file.getParent());
        Files.writeString(file, GSON.toJson(this) + "\n", StandardCharsets.UTF_8);
    }
}
