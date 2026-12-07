package mcrs.accel.light;

import java.util.Arrays;

/** Growable {@code long[]} record stream sent to the native engine (see crate docs, protocol.rs). */
final class Records {
    static final long TAG_CHUNK_ABSENT = 1;
    static final long TAG_CHUNK_KEEP = 2;
    static final long TAG_CHUNK = 3;
    static final long TAG_BLOCK = 4;
    static final long TAG_SOURCE_COLUMN = 5;
    static final long TAG_LAYER = 6;
    static final long TAG_LIGHT_ON = 7;
    static final long TAG_SKY_TOP = 8;
    static final long TAG_LOWEST_Y = 9;
    static final long TAG_PROPAGATE = 10;
    static final long TAG_CHUNK_FORGET = 11;

    static final long LAYER_ABSENT = 0;
    static final long LAYER_FILLED = 1;
    static final long LAYER_DATA = 2;

    static final long SECTION_SINGLE = 0;
    static final long SECTION_INDIRECT = 1;
    static final long SECTION_DIRECT = 2;

    long[] data = new long[1 << 16];
    int size;

    void reset() {
        size = 0;
        if (data.length > 1 << 22) data = new long[1 << 16]; // do not keep a huge buffer forever
    }

    private void ensure(int extra) {
        if (size + extra > data.length) {
            long n = Math.max((long) data.length * 2, (long) size + extra);
            if (n > Integer.MAX_VALUE - 16) throw new IllegalStateException("record stream too large");
            data = Arrays.copyOf(data, (int) n);
        }
    }

    void put(long a) {
        ensure(1);
        data[size++] = a;
    }

    void put(long a, long b) {
        ensure(2);
        data[size++] = a;
        data[size++] = b;
    }

    void put(long a, long b, long c) {
        ensure(3);
        data[size++] = a;
        data[size++] = b;
        data[size++] = c;
    }

    void put(long a, long b, long c, long d) {
        ensure(4);
        data[size++] = a;
        data[size++] = b;
        data[size++] = c;
        data[size++] = d;
    }

    void putAll(long[] values, int from, int count) {
        ensure(count);
        System.arraycopy(values, from, data, size, count);
        size += count;
    }
}
