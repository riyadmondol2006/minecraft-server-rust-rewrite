package mcrs.accel.light;

/**
 * Lighting part of {@code libmcrs_native} (Rust: {@code crates/mc-jni/src/light.rs} over
 * {@code crates/mc-accel-light}); loaded and ABI-checked by {@link mcrs.accel.NativeBridge}. Every
 * native method throws {@link RuntimeException} on any native error or panic.
 */
final class NativeLight {
    private NativeLight() {}

    /** One engine per dimension; the block-state light table is shared between identical calls. */
    static native long nativeCreate(int minY, int height, boolean hasSky, int[] stateProps, int[] stateFaces, byte[] faceOccludes,
            int faceCount, int bedrockState, int airState);

    static native void nativeDestroy(long handle);

    /** Apply one batch's record stream ({@code input[0..length)}) and return the propagation results. */
    static native long[] nativeRun(long handle, long[] input, int length);

    /** Mirrored chunks, engine columns, batches, ns applying / propagating / encoding, queue entries. */
    static native long[] nativeStats(long handle);
}
