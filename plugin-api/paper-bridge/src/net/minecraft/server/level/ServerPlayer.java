package net.minecraft.server.level;

import com.mojang.authlib.GameProfile;
import net.minecraft.network.Connection;
import net.minecraft.network.chat.Component;
import net.minecraft.network.protocol.PacketFlow;
import net.minecraft.server.MinecraftServer;
import net.minecraft.server.network.ServerGamePacketListenerImpl;
import net.minecraft.world.entity.EquipmentSlot;
import net.minecraft.world.entity.player.Inventory;
import net.minecraft.world.entity.player.Player;
import net.minecraft.world.item.ItemStack;
import org.bukkit.craftbukkit.entity.CraftPlayer;
import org.bukkit.craftbukkit.inventory.CraftItemStack;
import rine.paper.Proxies;
import rine.paper.RinePlayer;

import java.net.InetSocketAddress;
import java.util.ArrayList;
import java.util.List;

/**
 * Vanilla 26.3 `net.minecraft.server.level.ServerPlayer`.
 * Exposes `public ServerGamePacketListenerImpl connection;` — the exact field reflected by
 * ProtocolLib, GrimAC, PacketEvents, GSit, and Citizens.
 * Supports both real online players (backed by `RinePlayer`) and synthetic NPC players (Citizens/GSit).
 */
public class ServerPlayer extends Player {
    public final MinecraftServer server;
    public ServerGamePacketListenerImpl connection;
    private final RinePlayer bukkitBacking;
    private final ClientInformation clientInformation;
    private volatile CraftPlayer syntheticBukkit;

    /** Real online player constructor. */
    public ServerPlayer(MinecraftServer server, ServerLevel level, GameProfile profile, RinePlayer backing) {
        this(server, level, profile, backing, null);
    }

    /** Real online player constructor with explicit client remote address. */
    public ServerPlayer(MinecraftServer server, ServerLevel level, GameProfile profile, RinePlayer backing, InetSocketAddress remoteAddr) {
        super(level, profile);
        this.server = server;
        this.bukkitBacking = backing;
        this.clientInformation = ClientInformation.createDefault();
        Connection conn = new Connection(PacketFlow.SERVERBOUND, profile.name(), profile.id(), remoteAddr);
        this.connection = new ServerGamePacketListenerImpl(server, conn, this);
        if (server != null && server.getConnection() != null) {
            server.getConnection().acceptConnection(conn, profile.id(), profile.name(), 777);
        }
    }

    /** Synthetic NPC player constructor (Citizens pattern: `new ServerPlayer(server, level, profile)`). */
    public ServerPlayer(MinecraftServer server, ServerLevel level, GameProfile profile) {
        this(server, level, profile, ClientInformation.createDefault());
    }

    /** Synthetic NPC player constructor (GSit / Vanilla 26.3 pattern). */
    public ServerPlayer(MinecraftServer server, ServerLevel level, GameProfile profile, ClientInformation clientInformation) {
        super(level, profile);
        this.server = server;
        this.bukkitBacking = null;
        this.clientInformation = clientInformation != null ? clientInformation : ClientInformation.createDefault();
        this.connection = null;
    }

    public ServerLevel serverLevel() {
        return level instanceof ServerLevel sl ? sl : null;
    }

    public ClientInformation clientInformation() {
        return clientInformation;
    }

    @Override
    public CraftPlayer getBukkitEntity() {
        if (bukkitBacking != null) {
            return (CraftPlayer) bukkitBacking.asBukkit();
        }
        CraftPlayer cp = syntheticBukkit;
        if (cp == null) {
            synchronized (this) {
                cp = syntheticBukkit;
                if (cp == null) {
                    org.bukkit.entity.Player proxy = Proxies.implement(
                        org.bukkit.entity.Player.class,
                        new SyntheticPlayerDelegate(createRineDelegate())
                    );
                    cp = new CraftPlayer(proxy, this);
                    syntheticBukkit = cp;
                }
            }
        }
        return cp;
    }

    public final class SyntheticPlayerDelegate extends PlayerBukkitDelegate {
        public SyntheticPlayerDelegate(org.bukkit.entity.Entity base) {
            super(base);
        }

        public boolean isOnline() { return false; }
    }

    public boolean isSyntheticNpc() { return bukkitBacking == null; }

    public void sendSystemMessage(Component message) {
        sendSystemMessage(message, false);
    }

    public void sendSystemMessage(Component message, boolean overlay) {
        if (message == null || bukkitBacking == null) return;
        net.kyori.adventure.text.Component adv = message.toAdventure();
        if (overlay) {
            bukkitBacking.asBukkit().sendActionBar(adv);
        } else {
            bukkitBacking.asBukkit().sendMessage(adv);
        }
    }

    @Override
    public boolean isInWater() {
        return bukkitBacking != null && bukkitBacking.asBukkit().isInWater();
    }

    @Override
    public ItemStack getItemBySlot(EquipmentSlot slot) {
        if (bukkitBacking != null && slot != null) {
            org.bukkit.inventory.EquipmentSlot bs = switch (slot) {
                case MAINHAND -> org.bukkit.inventory.EquipmentSlot.HAND;
                case OFFHAND -> org.bukkit.inventory.EquipmentSlot.OFF_HAND;
                case FEET -> org.bukkit.inventory.EquipmentSlot.FEET;
                case LEGS -> org.bukkit.inventory.EquipmentSlot.LEGS;
                case CHEST -> org.bukkit.inventory.EquipmentSlot.CHEST;
                case HEAD -> org.bukkit.inventory.EquipmentSlot.HEAD;
                case BODY -> org.bukkit.inventory.EquipmentSlot.BODY;
                case SADDLE -> org.bukkit.inventory.EquipmentSlot.SADDLE;
            };
            org.bukkit.inventory.ItemStack item = bukkitBacking.asBukkit().getInventory().getItem(bs);
            return CraftItemStack.asNMSCopy(item);
        }
        return super.getItemBySlot(slot);
    }

    @Override
    public Inventory getInventory() {
        Inventory inv = super.getInventory();
        if (bukkitBacking != null) {
            org.bukkit.inventory.ItemStack[] contents = bukkitBacking.asBukkit().getInventory().getContents();
            List<ItemStack> target = inv.getContents();
            int len = Math.min(contents.length, target.size());
            for (int i = 0; i < len; i++) {
                target.set(i, CraftItemStack.asNMSCopy(contents[i]));
            }
        }
        return inv;
    }

    public void disconnect() {
        if (connection != null && connection.connection != null) {
            if (server != null && server.getConnection() != null) {
                server.getConnection().removeConnection(connection.connection);
            }
            connection.connection.disconnect();
        }
    }
}
