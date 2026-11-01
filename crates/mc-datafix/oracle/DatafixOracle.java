import java.io.*;
import java.lang.reflect.*;
import java.nio.file.*;
import java.util.*;

import com.google.gson.Gson;
import com.google.gson.JsonElement;
import com.mojang.datafixers.DSL;
import com.mojang.serialization.JsonOps;
import com.mojang.serialization.Dynamic;
import net.minecraft.SharedConstants;
import net.minecraft.nbt.*;
import net.minecraft.server.Bootstrap;
import net.minecraft.util.StrictJsonParser;
import net.minecraft.util.datafix.DataFixers;
import net.minecraft.util.datafix.fixes.References;

/**
 * Vanilla 26.3 DataFixerUpper oracle for mc-datafix differential tests (development only).
 * Reads TAB-separated job lines from stdin: {@code REFERENCE fromVersion in.nbt out.nbt [dimension generator]}
 * where REFERENCE is a field name of References (CHUNK, ENTITY_CHUNK, PLAYER, ...), files are
 * uncompressed named NBT. With a dimension, the chunk datafixing context is injected and removed
 * like SimpleRegionStorage.upgradeChunkTag. Files ending in .json (STATS, ADVANCEMENTS) are read with
 * StrictJsonParser and fixed with JsonOps like ServerStatsCounter / PlayerAdvancements (wrapCodec
 * removes DataVersion for advancements). Prints "ok <out>" or "err <out> <message>" per job.
 */
public class DatafixOracle {
    public static void main(String[] a) throws Exception {
        PrintStream out = new PrintStream(new FileOutputStream(FileDescriptor.out), true);
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();
        int target = SharedConstants.getCurrentVersion().dataVersion().version();
        String to = System.getenv("DATAFIX_TO");
        if (to != null && !to.isEmpty()) target = Integer.parseInt(to);
        var fixer = DataFixers.getDataFixer();
        BufferedReader in = new BufferedReader(new InputStreamReader(System.in));
        String line;
        while ((line = in.readLine()) != null) {
            line = line.trim();
            if (line.isEmpty()) continue;
            String[] p = line.split("\t");
            try {
                Field f = References.class.getField(p[0]);
                DSL.TypeReference ref = (DSL.TypeReference) f.get(null);
                int from = Integer.parseInt(p[1]);
                if (p[2].endsWith(".json")) {
                    JsonElement el;
                    try (Reader r = Files.newBufferedReader(Path.of(p[2]))) {
                        el = StrictJsonParser.parse(r);
                    }
                    Dynamic<JsonElement> dyn = new Dynamic<>(JsonOps.INSTANCE, el);
                    if (p[0].equals("ADVANCEMENTS")) dyn = dyn.remove("DataVersion");
                    JsonElement res = fixer.update(ref, dyn, from, target).getValue();
                    Files.writeString(Path.of(p[3]), new Gson().toJson(res));
                    out.println("ok\t" + p[3]);
                    continue;
                }
                CompoundTag tag = NbtIo.read(Path.of(p[2]));
                if (p.length > 4) {
                    CompoundTag ctx = new CompoundTag();
                    ctx.putString("dimension", p[4]);
                    if (p.length > 5 && !p[5].equals("-")) ctx.putString("generator", p[5]);
                    tag.put("__context", ctx);
                }
                Tag outTag = fixer.update(ref, new Dynamic<>(NbtOps.INSTANCE, tag), from, target).getValue();
                if (outTag instanceof CompoundTag c) {
                    c.remove("__context");
                    NbtIo.write(c, Path.of(p[3]));
                } else {
                    throw new IllegalStateException("result is not a compound: " + outTag);
                }
                out.println("ok\t" + p[3]);
            } catch (Throwable t) {
                out.println("err\t" + (p.length > 3 ? p[3] : "?") + "\t" + String.valueOf(t).replace('\n', ' '));
            }
        }
        System.exit(0);
    }
}
