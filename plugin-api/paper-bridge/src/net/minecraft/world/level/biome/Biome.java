package net.minecraft.world.level.biome;

import net.minecraft.core.Holder;
import net.minecraft.core.Registry;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;
import rine.paper.NativeBridge;

import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

/** Vanilla 26.3 `net.minecraft.world.level.biome.Biome`. */
public final class Biome {
    private static final ResourceKey<Registry<Biome>> BIOME_REG =
        ResourceKey.createRegistryKey(Identifier.withDefaultNamespace("worldgen/biome"));
    private static final Map<Integer, Holder<Biome>> BY_ID = new ConcurrentHashMap<>();
    private static final Map<String, Holder<Biome>> BY_KEY = new ConcurrentHashMap<>();

    public static final Holder<Biome> PLAINS = of("minecraft:plains");

    private final int id;
    private final String key;

    public Biome(int id, String key) {
        this.id = id;
        this.key = key == null || key.isEmpty() ? "minecraft:plains" : key;
    }

    public int getId() { return id; }
    public String getKey() { return key; }

    public static Holder<Biome> byId(int id) {
        return BY_ID.computeIfAbsent(id, k -> {
            String name = NativeBridge.biomeName(k);
            ResourceKey<Biome> rk = ResourceKey.create(BIOME_REG, Identifier.parse(name));
            return new Holder.Reference<>(rk, new Biome(k, name));
        });
    }

    public static Holder<Biome> of(String key) {
        String norm = (key == null || key.isEmpty()) ? "minecraft:plains" : (key.indexOf(':') < 0 ? "minecraft:" + key : key);
        return BY_KEY.computeIfAbsent(norm, k -> {
            int resolved = NativeBridge.resolveBiomeId(k);
            int id = resolved >= 0 ? resolved : 0;
            ResourceKey<Biome> rk = ResourceKey.create(BIOME_REG, Identifier.parse(k));
            Holder<Biome> holder = new Holder.Reference<>(rk, new Biome(id, k));
            if (resolved >= 0) {
                BY_ID.putIfAbsent(resolved, holder);
            }
            return holder;
        });
    }

    public static int resolveId(Holder<Biome> holder) {
        if (holder == null) return 0;
        if (holder.isBound() && holder.value() != null) {
            return holder.value().id;
        }
        return holder.unwrapKey()
            .map(rk -> Math.max(0, NativeBridge.resolveBiomeId(rk.location().toString())))
            .orElse(0);
    }

    @Override
    public String toString() {
        return key;
    }
}
