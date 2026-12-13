package net.minecraft.world.level;

import net.minecraft.server.level.ServerLevel;

/** Vanilla 26.3 `net.minecraft.world.level.ServerLevelAccessor`. */
public interface ServerLevelAccessor extends LevelAccessor {
    ServerLevel getLevel();
}
