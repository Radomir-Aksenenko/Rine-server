package net.minecraft.world.entity.ai.attributes;

import net.minecraft.core.Holder;

import java.util.ArrayList;
import java.util.Collection;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

/** Vanilla 26.3 `net.minecraft.world.entity.ai.attributes.AttributeMap`. */
public class AttributeMap {
    private final Map<Holder<Attribute>, AttributeInstance> attributes = new ConcurrentHashMap<>();

    public AttributeMap() {
        attributes.put(Attributes.MAX_HEALTH, new AttributeInstance(Attributes.MAX_HEALTH));
        attributes.put(Attributes.MOVEMENT_SPEED, new AttributeInstance(Attributes.MOVEMENT_SPEED));
        attributes.put(Attributes.SCALE, new AttributeInstance(Attributes.SCALE));
    }

    public AttributeInstance getInstance(Holder<Attribute> attribute) {
        if (attribute == null) return null;
        return attributes.computeIfAbsent(attribute, AttributeInstance::new);
    }

    public double getValue(Holder<Attribute> attribute) {
        AttributeInstance inst = getInstance(attribute);
        return inst != null ? inst.getValue() : 0.0;
    }

    public Collection<AttributeInstance> getSyncableAttributes() {
        List<AttributeInstance> out = new ArrayList<>();
        for (AttributeInstance inst : attributes.values()) {
            if (inst.getAttribute().value().isClientSyncable()) {
                out.add(inst);
            }
        }
        return out;
    }
}
