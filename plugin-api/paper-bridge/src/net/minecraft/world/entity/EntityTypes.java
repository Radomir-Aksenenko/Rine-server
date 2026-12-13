package net.minecraft.world.entity;

import net.minecraft.world.entity.decoration.ArmorStand;
import net.minecraft.world.entity.monster.Shulker;
import net.minecraft.world.entity.player.Player;

import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

/** Vanilla 26.3 `net.minecraft.world.entity.EntityTypes` with exact Protocol 777 entity type IDs. */
public final class EntityTypes {
    private static final Map<Integer, EntityType<?>> BY_ID = new ConcurrentHashMap<>();
    private static final Map<String, EntityType<?>> BY_KEY = new ConcurrentHashMap<>();

    public static final EntityType<AreaEffectCloud> AREA_EFFECT_CLOUD = reg("area_effect_cloud", 3, 6.0f, 0.5f);
    public static final EntityType<ArmorStand> ARMOR_STAND = reg("armor_stand", 5, 0.5f, 1.975f);
    public static final EntityType<Entity> BLOCK_DISPLAY = reg("block_display", 15, 0.0f, 0.0f);
    public static final EntityType<Entity> COW = reg("cow", 30, 0.9f, 1.4f);
    public static final EntityType<Entity> CREEPER = reg("creeper", 32, 0.6f, 1.7f);
    public static final EntityType<Entity> INTERACTION = reg("interaction", 70, 1.0f, 1.0f);
    public static final EntityType<Entity> ITEM = reg("item", 72, 0.25f, 0.25f);
    public static final EntityType<Entity> ITEM_DISPLAY = reg("item_display", 73, 0.0f, 0.0f);
    public static final EntityType<Entity> MARKER = reg("marker", 85, 0.0f, 0.0f);
    public static final EntityType<Entity> PIG = reg("pig", 101, 0.9f, 0.9f);
    public static final EntityType<Shulker> SHULKER = reg("shulker", 115, 1.0f, 1.0f);
    public static final EntityType<Entity> SKELETON = reg("skeleton", 118, 0.6f, 1.99f);
    public static final EntityType<Entity> TEXT_DISPLAY = reg("text_display", 135, 0.0f, 0.0f);
    public static final EntityType<Entity> VILLAGER = reg("villager", 143, 0.6f, 1.95f);
    public static final EntityType<Entity> ZOMBIE = reg("zombie", 154, 0.6f, 1.95f);
    public static final EntityType<Player> PLAYER = reg("player", 159, 0.6f, 1.8f);

    private static <T extends Entity> EntityType<T> reg(String name, int id, float w, float h) {
        EntityType<T> et = new EntityType<>("minecraft:" + name, id, w, h);
        BY_ID.put(id, et);
        BY_KEY.put(et.getKey(), et);
        return et;
    }

    public static EntityType<?> byId(int id) {
        return BY_ID.getOrDefault(id, ARMOR_STAND);
    }

    public static EntityType<?> byKey(String key) {
        if (key == null || key.isEmpty()) return ARMOR_STAND;
        String norm = key.contains(":") ? key : "minecraft:" + key;
        return BY_KEY.computeIfAbsent(norm, k -> new EntityType<>(k, 0, 0.6f, 1.8f));
    }

    private EntityTypes() {}
}
