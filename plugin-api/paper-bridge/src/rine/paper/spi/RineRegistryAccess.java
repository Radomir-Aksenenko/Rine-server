package rine.paper.spi;

import io.papermc.paper.registry.RegistryAccess;
import io.papermc.paper.registry.RegistryKey;
import org.bukkit.Keyed;
import org.bukkit.Material;
import org.bukkit.NamespacedKey;
import org.bukkit.Registry;
import org.bukkit.Sound;
import org.bukkit.attribute.Attribute;
import org.bukkit.block.Biome;
import org.bukkit.block.BlockType;
import org.bukkit.damage.DamageType;
import org.bukkit.inventory.ItemType;
import rine.paper.Proxies;

import java.util.Collections;
import java.util.Iterator;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;
import java.util.stream.Stream;

/**
 * ServiceLoader SPI for `io.papermc.paper.registry.RegistryAccess`.
 * Synthesizes `ItemType`, `BlockType`, `Biome`, `DamageType`, `Sound`, `Attribute`, and other
 * interface-backed registry entries on demand so Paper 26.3 static registry constants work natively.
 */
public final class RineRegistryAccess implements RegistryAccess {
    private final Map<Object, Registry<?>> byKey = new ConcurrentHashMap<>();

    @Override
    @SuppressWarnings({"unchecked", "removal"})
    public <T extends Keyed> Registry<T> getRegistry(Class<T> type) {
        return (Registry<T>) byKey.computeIfAbsent(type, k -> createRegistryFor(type));
    }

    @Override
    @SuppressWarnings("unchecked")
    public <T extends Keyed> Registry<T> getRegistry(RegistryKey<T> registryKey) {
        return (Registry<T>) byKey.computeIfAbsent(registryKey, k -> {
            if (registryKey == RegistryKey.ITEM) return createRegistryFor(ItemType.class);
            if (registryKey == RegistryKey.BLOCK) return createRegistryFor(BlockType.class);
            if (registryKey == RegistryKey.BIOME) return createRegistryFor(Biome.class);
            if (registryKey == RegistryKey.DAMAGE_TYPE) return createRegistryFor(DamageType.class);
            if (registryKey == RegistryKey.SOUND_EVENT) return createRegistryFor(Sound.class);
            if (registryKey == RegistryKey.ATTRIBUTE) return createRegistryFor(Attribute.class);
            return createRegistryFor(null);
        });
    }

    @SuppressWarnings("unchecked")
    private static <T extends Keyed> Registry<T> createRegistryFor(Class<?> elemType) {
        return Proxies.implement(Registry.class, new DynamicRegistryImpl<T>(elemType));
    }

    public static final class DynamicRegistryImpl<T extends Keyed> {
        private final Class<?> elemType;
        private final Map<NamespacedKey, T> map = new ConcurrentHashMap<>();

        DynamicRegistryImpl(Class<?> elemType) {
            this.elemType = elemType;
        }

        @SuppressWarnings("unchecked")
        public T get(NamespacedKey key) {
            if (key == null) return null;
            if (elemType == ItemType.class) {
                return map.computeIfAbsent(key, k -> (T) Proxies.implement(ItemType.class, new Object() {
                    public NamespacedKey getKey() { return k; }
                    public Material asMaterial() { return Material.matchMaterial(k.getKey()); }
                    public int getMaxStackSize() { return 64; }
                    public org.bukkit.inventory.ItemStack createItemStack() { return createItemStack(1); }
                    public org.bukkit.inventory.ItemStack createItemStack(int amount) {
                        return org.bukkit.craftbukkit.inventory.CraftItemStack.asCraftMirror(
                            new net.minecraft.world.item.ItemStack(net.minecraft.world.item.Item.byId(k.toString()), amount)
                        );
                    }
                }));
            }
            if (elemType == BlockType.class) {
                return map.computeIfAbsent(key, k -> (T) Proxies.implement(BlockType.class, new Object() {
                    public NamespacedKey getKey() { return k; }
                    public Material asMaterial() { return Material.matchMaterial(k.getKey()); }
                }));
            }
            if (elemType != null && elemType.isInterface()) {
                return map.computeIfAbsent(key, k -> (T) Proxies.implement((Class<T>) elemType, new Object() {
                    public NamespacedKey getKey() { return k; }
                    public net.kyori.adventure.key.Key key() { return k; }
                    public String name() { return k.getKey().toUpperCase(); }
                    @Override public String toString() { return k.toString(); }
                }));
            }
            return map.get(key);
        }

        public T get(net.kyori.adventure.key.Key key) {
            if (key == null) return null;
            if (key instanceof NamespacedKey nk) return get(nk);
            return get(NamespacedKey.fromString(key.asString()));
        }

        public Iterator<T> iterator() { return Collections.unmodifiableCollection(map.values()).iterator(); }
        public Stream<T> stream() { return map.values().stream(); }
        public int size() { return map.size(); }
    }
}
