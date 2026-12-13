package net.minecraft.world.entity.ai.attributes;

import net.minecraft.core.Holder;
import net.minecraft.resources.Identifier;

import java.util.Collection;
import java.util.Collections;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

/** Vanilla 26.3 `net.minecraft.world.entity.ai.attributes.AttributeInstance`. */
public class AttributeInstance {
    private final Holder<Attribute> attribute;
    private double baseValue;
    private final Map<Identifier, AttributeModifier> modifiers = new ConcurrentHashMap<>();

    public AttributeInstance(Holder<Attribute> attribute) {
        this.attribute = attribute;
        this.baseValue = attribute.value().getDefaultValue();
    }

    public Holder<Attribute> getAttribute() { return attribute; }
    public double getBaseValue() { return baseValue; }
    public void setBaseValue(double baseValue) { this.baseValue = baseValue; }
    public Collection<AttributeModifier> getModifiers() { return Collections.unmodifiableCollection(modifiers.values()); }
    public void addTransientModifier(AttributeModifier modifier) { modifiers.put(modifier.id(), modifier); }
    public void removeModifier(Identifier id) { modifiers.remove(id); }

    public double getValue() {
        double d = baseValue;
        for (AttributeModifier mod : modifiers.values()) {
            if (mod.operation() == AttributeModifier.Operation.ADD_VALUE) d += mod.amount();
        }
        double e = d;
        for (AttributeModifier mod : modifiers.values()) {
            if (mod.operation() == AttributeModifier.Operation.ADD_MULTIPLIED_BASE) e += d * mod.amount();
        }
        for (AttributeModifier mod : modifiers.values()) {
            if (mod.operation() == AttributeModifier.Operation.ADD_MULTIPLIED_TOTAL) e *= (1.0 + mod.amount());
        }
        return e;
    }
}
