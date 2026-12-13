package net.minecraft.network.protocol.game;

import net.minecraft.core.Holder;
import net.minecraft.network.FriendlyByteBuf;
import net.minecraft.network.protocol.Packet;
import net.minecraft.world.entity.ai.attributes.Attribute;
import net.minecraft.world.entity.ai.attributes.AttributeInstance;
import net.minecraft.world.entity.ai.attributes.AttributeModifier;

import java.util.ArrayList;
import java.util.Collection;
import java.util.List;

/** Protocol 777 `ClientboundUpdateAttributesPacket` (`C_UPDATE_ATTRIBUTES = 134`). */
public class ClientboundUpdateAttributesPacket implements Packet<Object> {
    private final int entityId;
    private final List<AttributeSnapshot> attributes;

    public ClientboundUpdateAttributesPacket(int entityId, Collection<AttributeInstance> values) {
        this.entityId = entityId;
        this.attributes = new ArrayList<>();
        if (values != null) {
            for (AttributeInstance value : values) {
                this.attributes.add(new AttributeSnapshot(
                    value.getAttribute(), value.getBaseValue(), value.getModifiers()
                ));
            }
        }
    }

    public int getEntityId() { return entityId; }
    public List<AttributeSnapshot> getValues() { return attributes; }

    @Override
    public int packetId() {
        return PacketIds.C_UPDATE_ATTRIBUTES;
    }

    @Override
    public void write(FriendlyByteBuf buf) {
        buf.writeVarInt(entityId);
        buf.writeVarInt(attributes.size());
        for (AttributeSnapshot snap : attributes) {
            buf.writeVarInt(snap.attribute().value().registryId());
            buf.writeDouble(snap.base());
            Collection<AttributeModifier> mods = snap.modifiers();
            buf.writeVarInt(mods.size());
            for (AttributeModifier mod : mods) {
                buf.writeUtf(mod.id().toString());
                buf.writeDouble(mod.amount());
                buf.writeVarInt(mod.operation().id());
            }
        }
    }

    public record AttributeSnapshot(Holder<Attribute> attribute, double base, Collection<AttributeModifier> modifiers) {}
}
