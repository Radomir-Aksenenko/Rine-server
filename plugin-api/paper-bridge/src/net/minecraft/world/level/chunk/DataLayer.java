package net.minecraft.world.level.chunk;

import java.util.Arrays;

/** Vanilla 26.3 `net.minecraft.world.level.chunk.DataLayer` (2048-byte 4-bit nibble array). */
public class DataLayer {
    public static final int LAYER_COUNT = 16;
    public static final int LAYER_SIZE = 128;
    public static final int SIZE = 2048;

    protected byte[] data;
    private int defaultValue;

    public DataLayer() {
        this(0);
    }

    public DataLayer(int defaultValue) {
        this.defaultValue = defaultValue;
    }

    public DataLayer(byte[] data) {
        this.data = data;
        this.defaultValue = 0;
        if (data != null && data.length != SIZE) {
            throw new IllegalArgumentException("DataLayer should be 2048 bytes not: " + data.length);
        }
    }

    public int get(int x, int y, int z) {
        return get(getIndex(x, y, z));
    }

    public void set(int x, int y, int z, int val) {
        set(getIndex(x, y, z), val);
    }

    private static int getIndex(int x, int y, int z) {
        return ((y & 15) << 8) | ((z & 15) << 4) | (x & 15);
    }

    private int get(int index) {
        if (this.data == null) return this.defaultValue;
        int pos = index >> 1;
        int nibble = index & 1;
        return (this.data[pos] >> (4 * nibble)) & 15;
    }

    private void set(int index, int val) {
        byte[] d = getData();
        int pos = index >> 1;
        int nibble = index & 1;
        int mask = ~(15 << (4 * nibble));
        int valueToSet = (val & 15) << (4 * nibble);
        d[pos] = (byte) ((d[pos] & mask) | valueToSet);
    }

    public void fill(int value) {
        this.defaultValue = value;
        this.data = null;
    }

    private static byte packFilled(int value) {
        byte packed = (byte) value;
        for (int i = 4; i < 8; i += 4) {
            packed = (byte) (packed | (value << i));
        }
        return packed;
    }

    public byte[] getData() {
        if (this.data == null) {
            this.data = new byte[SIZE];
            if (this.defaultValue != 0) {
                Arrays.fill(this.data, packFilled(this.defaultValue));
            }
        }
        return this.data;
    }

    public DataLayer copy() {
        return this.data == null ? new DataLayer(this.defaultValue) : new DataLayer(this.data.clone());
    }

    public boolean isDefinitelyHomogenous() { return this.data == null; }
    public boolean isDefinitelyFilledWith(int value) { return this.data == null && this.defaultValue == value; }
    public boolean isEmpty() { return this.data == null && this.defaultValue == 0; }
}
