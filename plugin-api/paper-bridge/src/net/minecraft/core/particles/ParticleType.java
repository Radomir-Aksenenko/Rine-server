package net.minecraft.core.particles;

/** Vanilla 26.3 `net.minecraft.core.particles.ParticleType`. */
public abstract class ParticleType<T extends ParticleOptions> {
    private final boolean overrideLimiter;
    private final int id;
    private final String name;

    protected ParticleType(boolean overrideLimiter, int id, String name) {
        this.overrideLimiter = overrideLimiter;
        this.id = id;
        this.name = name;
    }

    public boolean getOverrideLimiter() { return overrideLimiter; }
    public int id() { return id; }
    public String name() { return name; }
}
