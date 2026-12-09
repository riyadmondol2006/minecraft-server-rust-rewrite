package mcrs.accel;

import java.io.IOException;
import java.io.InputStream;
import java.nio.file.AtomicMoveNotSupportedException;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardCopyOption;
import java.security.MessageDigest;
import java.util.HexFormat;
import java.util.Locale;

/**
 * JNI surface of {@code libmcrs_native} (Rust crate {@code crates/mc-jni}). Every native method
 * throws {@link RuntimeException} on any native error or panic; callers fall back to vanilla.
 */
public final class NativeBridge {
    /** Must equal {@code mc_jni::ABI_VERSION}. */
    public static final int ABI_VERSION = 4;

    private static volatile boolean loaded;
    private static volatile String loadError = "not loaded";

    private NativeBridge() {}

    public static native int abiVersion();

    public static native String version();

    public static native String[] blockStateKeys();

    /** {@code flags} bit 0: also load the placed features of the biomes (needed by {@link #decorate}). */
    public static native long createGenerator(String dimension, long seed, byte[] resources, String levelStemJson, String[] biomeNames, int[] paletteBits, int flags);

    /** Decoration of a chunk as a write log (format: {@code crates/mc-jni/src/features.rs}). */
    public static native long[] decorate(long handle, long[] snapshot);

    /** Verification: native decoration of {@code before} vs vanilla's result {@code after}; null = identical. */
    public static native String compareDecoration(long handle, long[] before, long[] after);

    public static native void freeGenerator(long handle);

    public static native String[] biomeNames(long handle);

    public static native long[] buildTerrain(long handle, int[] input);

    /** Biome index of every quart of the chunk ({@code (qy * 4 + qz) * 4 + qx}), or null when vanilla must decide (R-tree tie). */
    public static native int[] buildBiomes(long handle, int chunkX, int chunkZ);

    public static native int[] sampleBiomes(long handle, int[] quartXyz);

    public static native float[] sampleRouter(long handle, String field, int[] xyz);

    public static boolean isLoaded() {
        return loaded;
    }

    public static String loadError() {
        return loadError;
    }

    /** {@code linux-x86_64}, {@code windows-x86_64}, {@code macos-aarch64}, ... or null. */
    public static String platform() {
        String os = System.getProperty("os.name", "").toLowerCase(Locale.ROOT);
        String arch = System.getProperty("os.arch", "").toLowerCase(Locale.ROOT);
        String o = os.contains("linux") ? "linux" : os.contains("windows") ? "windows" : (os.contains("mac") || os.contains("darwin")) ? "macos" : null;
        String a = switch (arch) {
            case "amd64", "x86_64" -> "x86_64";
            case "aarch64", "arm64" -> "aarch64";
            default -> null;
        };
        return o == null || a == null ? null : o + "-" + a;
    }

    static String libraryName(String platform) {
        if (platform.startsWith("windows")) return "mcrs_native.dll";
        if (platform.startsWith("macos")) return "libmcrs_native.dylib";
        return "libmcrs_native.so";
    }

    /**
     * Extract {@code natives/<platform>/<lib>} from the mod jar into {@code cacheRoot/<sha256 prefix>/}
     * (content-addressed, so different mod versions never clash) and load it. Never throws.
     */
    public static synchronized boolean load(Path cacheRoot) {
        if (loaded) return true;
        try {
            String override = System.getProperty("mcrs.accel.nativeLibrary");
            Path lib;
            if (override != null && !override.isEmpty()) {
                lib = Path.of(override);
            } else {
                String platform = platform();
                if (platform == null) {
                    loadError = "unsupported platform " + System.getProperty("os.name") + "/" + System.getProperty("os.arch");
                    return false;
                }
                String name = libraryName(platform);
                String resource = "/natives/" + platform + "/" + name;
                byte[] bytes;
                try (InputStream in = NativeBridge.class.getResourceAsStream(resource)) {
                    if (in == null) {
                        loadError = "no native library for " + platform + " in this jar (expected " + resource + ")";
                        return false;
                    }
                    bytes = in.readAllBytes();
                }
                String hash = HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(bytes)).substring(0, 16);
                Path dir = cacheRoot.resolve(platform + "-" + hash);
                lib = dir.resolve(name);
                if (!Files.isRegularFile(lib) || Files.size(lib) != bytes.length) {
                    Files.createDirectories(dir);
                    Path tmp = Files.createTempFile(dir, "lib", ".tmp");
                    Files.write(tmp, bytes);
                    try {
                        Files.move(tmp, lib, StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING);
                    } catch (AtomicMoveNotSupportedException e) {
                        Files.move(tmp, lib, StandardCopyOption.REPLACE_EXISTING);
                    }
                }
            }
            System.load(lib.toAbsolutePath().toString());
            int abi = abiVersion();
            if (abi != ABI_VERSION) {
                loadError = "native library ABI " + abi + " does not match the mod (" + ABI_VERSION + ")";
                return false;
            }
            loaded = true;
            loadError = null;
            return true;
        } catch (IOException | UnsatisfiedLinkError | RuntimeException | java.security.NoSuchAlgorithmException e) {
            loadError = e.getClass().getSimpleName() + ": " + e.getMessage();
            return false;
        }
    }
}
