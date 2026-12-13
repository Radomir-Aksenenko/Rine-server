package net.minecraft.network.protocol.game;

import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.protocol.Packet;
import net.minecraft.world.InteractionHand;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.item.component.SwingAnimation;

/** Protocol 777 `ClientboundSwingAnimationPacket` (`C_SWING_ANIMATION = 123`). */
public record ClientboundSwingAnimationPacket(int entityId, InteractionHand hand, SwingAnimation animation) implements Packet<Object> {
    public ClientboundSwingAnimationPacket(Entity entity, InteractionHand hand, SwingAnimation animation) {
        this(entity.getId(), hand, animation);
    }

    @Override
    public int packetId() {
        return PacketIds.C_SWING_ANIMATION;
    }

    @Override
    public void write(FriendlyByteBuf buf) {
        buf.writeVarInt(entityId);
        buf.writeVarInt(hand.getId());
        buf.writeVarInt(animation.type().getId());
        buf.writeVarInt(animation.duration());
    }
}
