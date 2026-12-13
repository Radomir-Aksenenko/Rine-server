package net.minecraft.server.network;

import net.minecraft.network.Connection;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.world.entity.PositionMoveRotation;
import net.minecraft.world.phys.Vec3;
import org.bukkit.Location;
import org.bukkit.World;

import java.util.Set;

/**
 * Vanilla 26.3 `net.minecraft.server.network.ServerGamePacketListenerImpl`.
 * Exposes `public ServerPlayer player;` and inherits `public final Connection connection;`.
 */
public class ServerGamePacketListenerImpl extends ServerCommonPacketListenerImpl {
    public ServerPlayer player;

    public ServerGamePacketListenerImpl(MinecraftServer server, Connection connection, ServerPlayer player) {
        super(server, connection);
        this.player = player;
    }

    public ServerPlayer getPlayer() { return player; }

    public void teleport(double x, double y, double z, float yaw, float pitch) {
        if (player != null) {
            player.setPos(x, y, z);
            player.setYRot(yaw);
            player.setXRot(pitch);
        }
    }

    public void internalTeleport(PositionMoveRotation change, Set<?> relatives) {
        if (player == null || change == null) return;
        Vec3 pos = change.position();
        player.absSnapTo(pos.x, pos.y, pos.z, change.yRot(), change.xRot());
        org.bukkit.entity.Player bp = player.getBukkitEntity();
        if (bp != null && !player.isSyntheticNpc()) {
            World w = bp.getWorld();
            bp.teleport(new Location(w, pos.x, pos.y, pos.z, change.yRot(), change.xRot()));
        }
    }

    public void resetPosition() {
        if (player != null) {
            player.yRotO = player.getYRot();
            player.xRotO = player.getXRot();
        }
    }
}
