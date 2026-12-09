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

    /** Additional registries the native decoration reads (only exported with features on). */
    private static final List<ResourceKey<? extends Registry<?>>> FEATURE_REGISTRIES = List.of(
            Registries.FEATURE,
            Registries.PLACED_FEATURE,
            Registries.PROCESSOR_LIST,
            Registries.BLOCK_STATE_PROVIDER);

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

    /** {@code featureServer} non-null: also export what the native decoration reads (features, templates). */
    public static RegistryExport of(RegistryAccess access, net.minecraft.server.MinecraftServer featureServer) {
        RegistryExport e = new RegistryExport();
        RegistryOps<JsonElement> ops = RegistryOps.create(JsonOps.INSTANCE, access);
        for (ResourceKey<? extends Registry<?>> key : CODEC_REGISTRIES) {
            e.exportRegistry(access, ops, key);
        }
        boolean features = featureServer != null;
        if (features) {
            for (ResourceKey<? extends Registry<?>> key : FEATURE_REGISTRIES) {
                e.exportRegistry(access, ops, key);
            }
            e.exportTags(access, Registries.PLACED_FEATURE);
            e.exportTemplates(featureServer);
        }
        e.exportBiomes(access, features);
        e.exportTags(access, Registries.BLOCK);
        e.exportTags(access, Registries.BIOME);
        e.exportTags(access, Registries.CARVER);
        return e;
    }

    /** Structure template files of the server's resources (fossils, wells, springs use them). */
    private void exportTemplates(net.minecraft.server.MinecraftServer server) {
        var resources = server.getResourceManager().listResources("structure", id -> id.getPath().endsWith(".nbt"));
        for (var entry : resources.entrySet()) {
            Identifier id = entry.getKey();
            try (java.io.InputStream in = entry.getValue().open()) {
                putBytes("data/" + id.getNamespace() + "/" + id.getPath(), in.readAllBytes());
            } catch (java.io.IOException ex) {
                failures.add(id + ": " + ex);
            }
        }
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

    /** Biomes reduced to what the native steps read: climate settings, carvers (and placed features). */
    private void exportBiomes(RegistryAccess access, boolean features) {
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
            if (features) {
                // vanilla's own codec (step lists of ids, tags or inline placed features)
                DataResult<JsonElement> r = net.minecraft.world.level.biome.BiomeGenerationSettings.CODEC.codec()
                        .encodeStart(RegistryOps.create(JsonOps.INSTANCE, access), b.getGenerationSettings());
                if (r.result().isPresent() && r.result().get() instanceof JsonObject g && g.has("features")) {
                    o.add("features", exact(g.get("features")));
                } else {
                    failures.add(dir + "/" + id + ": unencodable placed features");
                }
            }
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

    /** Add a binary resource (structure templates). */
    public void putBytes(String path, byte[] d) {
        byte[] p = path.getBytes(StandardCharsets.UTF_8);
        writeInt(p.length);
        out.writeBytes(p);
        writeInt(d.length);
        out.writeBytes(d);
        entries++;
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
