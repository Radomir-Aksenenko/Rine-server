package net.minecraft.world.level.gameevent;

import net.minecraft.core.Holder;
import net.minecraft.core.Registry;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.ResourceKey;

/** Vanilla 26.3 `net.minecraft.world.level.gameevent.GameEvent`. */
public record GameEvent(int notificationRadius) {
    private static final ResourceKey<Registry<GameEvent>> REGISTRY =
        ResourceKey.createRegistryKey(Identifier.withDefaultNamespace("game_event"));

    public static final Holder.Reference<GameEvent> ENTITY_MOUNT = register("entity_mount", 16);
    public static final Holder.Reference<GameEvent> ENTITY_DISMOUNT = register("entity_dismount", 16);

    private static Holder.Reference<GameEvent> register(String name, int radius) {
        return new Holder.Reference<>(
            ResourceKey.create(REGISTRY, Identifier.withDefaultNamespace(name)),
            new GameEvent(radius)
        );
    }
}
