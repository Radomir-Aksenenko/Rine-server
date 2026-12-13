package net.minecraft.world.entity;

/** Vanilla 26.3 `net.minecraft.world.entity.EntityType`. */
public class EntityType<T extends Entity> {
    private final String key;
    private final int id;
    private final float width;
    private final float height;

    public EntityType(String key, int id, float width, float height) {
        this.key = key.contains(":") ? key : "minecraft:" + key;
        this.id = id;
        this.width = width;
        this.height = height;
    }

    public String getKey() { return key; }
    public int getId() { return id; }
    public float getWidth() { return width; }
    public float getHeight() { return height; }
    public boolean canSerialize() { return true; }

    @Override
    public String toString() { return key; }
}
