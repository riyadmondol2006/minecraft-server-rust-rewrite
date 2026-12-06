package mcrs.accel;

import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonPrimitive;
import com.mojang.serialization.Codec;
import com.mojang.serialization.DataResult;
import com.mojang.serialization.JsonOps;
import java.io.ByteArrayOutputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import net.minecraft.core.Holder;
import net.minecraft.core.HolderSet;
import net.minecraft.core.Registry;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.Registries;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.resources.RegistryOps;
import net.minecraft.resources.ResourceKey;
import net.minecraft.world.level.biome.Biome;
import net.minecraft.world.level.levelgen.carver.WorldCarver;

/**
 * The effective worldgen data of a running server, encoded back to data-pack JSON with the vanilla
 * codecs (so data packs and mods that only use vanilla types are honoured), packed into the blob
 * format of {@code mc_jni::MemSource}. Floats are written as their exact double value so the Rust
 * side reads back the very same {@code float}.
 */
public final class RegistryExport {
    /** Registries the native terrain generator reads (besides biomes and tags, written below). */
    private static final List<ResourceKey<? extends Registry<?>>> CODEC_REGISTRIES = List.of(
            Registries.NOISE_SETTINGS,
            Registries.NOISE,
            Registries.DENSITY_FUNCTION,
            Registries.MATERIAL_RULE,
            Registries.MATERIAL_CONDITION,
            Registries.CARVER);

    private final ByteArrayOutputStream out = new ByteArrayOutputStream(1 << 20);
    private int entries;
    /** Entries that failed to encode ("registry/id: error"); only fatal if the generator needs them. */
    public final List<String> failures = new ArrayList<>();

    public byte[] blob() {
        return out.toByteArray();
    }

    public int entries() {
        return entries;
    }

    public static RegistryExport of(RegistryAccess access) {
        RegistryExport e = new RegistryExport();
        RegistryOps<JsonElement> ops = RegistryOps.create(JsonOps.INSTANCE, access);
        for (ResourceKey<? extends Registry<?>> key : CODEC_REGISTRIES) {
            e.exportRegistry(access, ops, key);
        }
        e.exportBiomes(access);
        e.exportTags(access, Registries.BLOCK);
        e.exportTags(access, Registries.BIOME);
        e.exportTags(access, Registries.CARVER);
        return e;
    }

    @SuppressWarnings("unchecked")
    private static <T> Codec<T> codecFor(ResourceKey<? extends Registry<T>> key) {
        for (RegistryDataLoader.RegistryData<?> d : RegistryDataLoader.WORLD_REGISTRIES) {
            if (d.key().equals(key)) return (Codec<T>) d.elementCodec();
        }
        throw new IllegalStateException("no codec for registry " + key.identifier());
    }

    @SuppressWarnings({"unchecked", "rawtypes"})
    private void exportRegistry(RegistryAccess access, RegistryOps<JsonElement> ops, ResourceKey key) {
        Registry<Object> registry = (Registry<Object>) access.lookupOrThrow(key);
        Codec<Object> codec = codecFor(key);
        String dir = Registries.elementsDirPath(key);
        for (Map.Entry<ResourceKey<Object>, Object> entry : registry.entrySet()) {
            Identifier id = entry.getKey().identifier();
            DataResult<JsonElement> r = codec.encodeStart(ops, entry.getValue());
            Optional<JsonElement> json = r.result();
            if (json.isEmpty()) {
                failures.add(dir + "/" + id + ": " + r.error().map(Object::toString).orElse("?"));
                continue;
            }
            put("data/" + id.getNamespace() + "/" + dir + "/" + id.getPath() + ".json", exact(json.get()));
        }
    }

    /** Biomes reduced to what the terrain stage reads: climate settings and carvers. */
    private void exportBiomes(RegistryAccess access) {
        Registry<Biome> biomes = access.lookupOrThrow(Registries.BIOME);
        String dir = Registries.elementsDirPath(Registries.BIOME);
        for (Map.Entry<ResourceKey<Biome>, Biome> entry : biomes.entrySet()) {
            Biome b = entry.getValue();
            JsonObject o = new JsonObject();
            o.addProperty("has_precipitation", b.hasPrecipitation());
            o.add("temperature", new JsonPrimitive((double) b.getBaseTemperature()));
            o.addProperty("temperature_modifier", b.climateSettings.temperatureModifier().getSerializedName());
            JsonArray carvers = new JsonArray();
            boolean ok = true;
            for (Holder<WorldCarver> c : b.getGenerationSettings().getCarvers()) {
                Optional<ResourceKey<WorldCarver>> k = c.unwrapKey();
                if (k.isEmpty()) {
                    // inline carver: encode it in place
                    DataResult<JsonElement> r = codecFor(Registries.CARVER).encodeStart(RegistryOps.create(JsonOps.INSTANCE, access), c.value());
                    if (r.result().isEmpty()) {
                        ok = false;
                        break;
                    }
                    carvers.add(exact(r.result().get()));
                } else {
                    carvers.add(k.get().identifier().toString());
                }
            }
            Identifier id = entry.getKey().identifier();
            if (!ok) {
                failures.add(dir + "/" + id + ": unencodable inline carver");
                continue;
            }
            o.add("carvers", carvers);
            put("data/" + id.getNamespace() + "/" + dir + "/" + id.getPath() + ".json", o);
        }
    }

    private <T> void exportTags(RegistryAccess access, ResourceKey<? extends Registry<T>> key) {
        Registry<T> registry = access.lookupOrThrow(key);
        String dir = Registries.tagsDirPath(key);
        registry.getTags().forEach(named -> {
            Identifier tag = named.key().location();
            JsonArray values = new JsonArray();
            for (Holder<T> h : (HolderSet<T>) named) {
                h.unwrapKey().ifPresent(k -> values.add(k.identifier().toString()));
            }
            JsonObject o = new JsonObject();
            o.add("values", values);
            put("data/" + tag.getNamespace() + "/" + dir + "/" + tag.getPath() + ".json", o);
        });
    }

    /** Add a resource (also used for synthetic entries such as inline noise settings). */
    public void put(String path, JsonElement json) {
        byte[] p = path.getBytes(StandardCharsets.UTF_8);
        byte[] d = json.toString().getBytes(StandardCharsets.UTF_8);
        writeInt(p.length);
        out.writeBytes(p);
        writeInt(d.length);
        out.writeBytes(d);
        entries++;
    }

    private void writeInt(int v) {
        out.write(v & 0xff);
        out.write((v >>> 8) & 0xff);
        out.write((v >>> 16) & 0xff);
        out.write((v >>> 24) & 0xff);
    }

    /** Replace {@code Float} numbers by the equal {@code Double} (exact in decimal round trips). */
    public static JsonElement exact(JsonElement e) {
        if (e instanceof JsonPrimitive p && p.isNumber() && p.getAsNumber() instanceof Float f) {
            return new JsonPrimitive((double) f);
        }
        if (e instanceof JsonObject o) {
            JsonObject r = new JsonObject();
            for (Map.Entry<String, JsonElement> m : o.entrySet()) r.add(m.getKey(), exact(m.getValue()));
            return r;
        }
        if (e instanceof JsonArray a) {
            JsonArray r = new JsonArray(a.size());
            for (JsonElement x : a) r.add(exact(x));
            return r;
        }
        return e;
    }
}
