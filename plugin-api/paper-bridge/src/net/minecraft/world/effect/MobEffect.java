package net.minecraft.world.effect;

/** Vanilla 26.3 `net.minecraft.world.effect.MobEffect`. */
public class MobEffect {
    private final String id;
    private final int registryId;

    public MobEffect(String id, int registryId) {
        this.id = id;
        this.registryId = registryId;
    }

    public String getId() { return id; }
    public int getRegistryId() { return registryId; }
}
