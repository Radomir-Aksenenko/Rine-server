package net.minecraft.world.entity.ai.attributes;

/** Vanilla 26.3 `net.minecraft.world.entity.ai.attributes.Attribute`. */
public class Attribute {
    private final String descriptionId;
    private final double defaultValue;
    private final int registryId;
    private boolean syncable;

    public Attribute(String descriptionId, double defaultValue, int registryId) {
        this.descriptionId = descriptionId;
        this.defaultValue = defaultValue;
        this.registryId = registryId;
    }

    public String getDescriptionId() { return descriptionId; }
    public double getDefaultValue() { return defaultValue; }
    public int registryId() { return registryId; }
    public boolean isClientSyncable() { return syncable; }

    public Attribute setSyncable(boolean syncable) {
        this.syncable = syncable;
        return this;
    }
}
