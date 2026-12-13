package net.minecraft.network.protocol.game;

import com.mojang.authlib.GameProfile;
import com.mojang.authlib.properties.Property;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.chat.Component;
import net.minecraft.network.chat.RemoteChatSession;
import net.minecraft.network.protocol.Packet;
import net.minecraft.server.level.ServerPlayer;
import net.minecraft.world.level.GameType;

import java.util.Collection;
import java.util.EnumSet;
import java.util.List;
import java.util.UUID;

/** Protocol 777 `ClientboundPlayerInfoUpdatePacket` (`C_PLAYER_INFO_UPDATE = 71`), used by Citizens NPCs. */
public class ClientboundPlayerInfoUpdatePacket implements Packet<Object> {
    public enum Action {
        ADD_PLAYER(0),
        INITIALIZE_CHAT(1),
        UPDATE_GAME_MODE(2),
        UPDATE_LISTED(3),
        UPDATE_LATENCY(4),
        UPDATE_DISPLAY_NAME(5),
        UPDATE_LIST_ORDER(6),
        UPDATE_HAT(7);

        final int bit;
        Action(int bit) { this.bit = bit; }
    }

    private final EnumSet<Action> actions;
    private final List<Entry> entries;

    public record Entry(
        UUID profileId,
        GameProfile profile,
        boolean listed,
        int latency,
        GameType gameMode,
        Component displayName,
        boolean showHat,
        int listOrder,
        RemoteChatSession.Data chatSession
    ) {
        public Entry(UUID profileId, GameProfile profile, boolean listed, int latency, int gameMode) {
            this(profileId, profile, listed, latency, GameType.byId(gameMode), null, true, 0, null);
        }

        public Entry(UUID profileId, GameProfile profile, boolean listed, int latency, GameType gameMode) {
            this(profileId, profile, listed, latency, gameMode != null ? gameMode : GameType.DEFAULT_MODE, null, true, 0, null);
        }
    }

    public ClientboundPlayerInfoUpdatePacket(Action action, ServerPlayer player) {
        this(EnumSet.of(action), List.of(new Entry(
            player.getUUID(), player.getGameProfile(), true, 0, GameType.DEFAULT_MODE, null, true, 0, null
        )));
    }

    public ClientboundPlayerInfoUpdatePacket(EnumSet<Action> actions, Collection<?> items) {
        this.actions = EnumSet.copyOf(actions);
        java.util.List<Entry> list = new java.util.ArrayList<>();
        if (items != null) {
            for (Object o : items) {
                if (o instanceof Entry e) {
                    list.add(e);
                } else if (o instanceof ServerPlayer sp) {
                    list.add(new Entry(sp.getUUID(), sp.getGameProfile(), true, 0, GameType.DEFAULT_MODE, null, true, 0, null));
                }
            }
        }
        this.entries = List.copyOf(list);
    }

    public ClientboundPlayerInfoUpdatePacket(EnumSet<Action> actions, Entry entry) {
        this(actions, List.of(entry));
    }

    @Override public int packetId() { return PacketIds.C_PLAYER_INFO_UPDATE; }
    public EnumSet<Action> actions() { return actions; }
    public List<Entry> entries() { return entries; }
    public List<Entry> newEntries() { return actions.contains(Action.ADD_PLAYER) ? entries : List.of(); }

    @Override
    public void write(FriendlyByteBuf buf) {
        int mask = 0;
        for (Action a : actions) mask |= (1 << a.bit);
        buf.writeByte(mask);
        buf.writeVarInt(entries.size());
        for (Entry e : entries) {
            buf.writeUUID(e.profileId());
            if (actions.contains(Action.ADD_PLAYER)) {
                GameProfile gp = e.profile();
                buf.writeUtf(gp != null && gp.name() != null ? gp.name() : "NPC");
                Collection<Property> props = gp != null && gp.properties() != null ? gp.properties().values() : List.of();
                buf.writeVarInt(props.size());
                for (Property p : props) {
                    buf.writeUtf(p.name());
                    buf.writeUtf(p.value());
                    buf.writeBoolean(p.hasSignature());
                    if (p.hasSignature()) buf.writeUtf(p.signature());
                }
            }
            if (actions.contains(Action.INITIALIZE_CHAT)) {
                buf.writeBoolean(false);
            }
            if (actions.contains(Action.UPDATE_GAME_MODE)) {
                buf.writeVarInt(e.gameMode() != null ? e.gameMode().getId() : 0);
            }
            if (actions.contains(Action.UPDATE_LISTED)) {
                buf.writeBoolean(e.listed());
            }
            if (actions.contains(Action.UPDATE_LATENCY)) {
                buf.writeVarInt(e.latency());
            }
            if (actions.contains(Action.UPDATE_DISPLAY_NAME)) {
                if (e.displayName() != null) {
                    buf.writeBoolean(true);
                    buf.writeNetworkNbt(e.displayName().toNbt());
                } else {
                    buf.writeBoolean(false);
                }
            }
            if (actions.contains(Action.UPDATE_LIST_ORDER)) {
                buf.writeVarInt(e.listOrder());
            }
            if (actions.contains(Action.UPDATE_HAT)) {
                buf.writeBoolean(e.showHat());
            }
        }
    }
}
