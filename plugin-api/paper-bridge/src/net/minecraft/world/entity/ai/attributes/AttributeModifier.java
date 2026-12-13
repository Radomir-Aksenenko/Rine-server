package net.minecraft.world.entity.ai.attributes;

import net.minecraft.resources.Identifier;

/** Vanilla 26.3 `net.minecraft.world.entity.ai.attributes.AttributeModifier`. */
public record AttributeModifier(Identifier id, double amount, Operation operation) {
    public enum Operation {
        ADD_VALUE("add_value", 0),
        ADD_MULTIPLIED_BASE("add_multiplied_base", 1),
        ADD_MULTIPLIED_TOTAL("add_multiplied_total", 2);

        private final String name;
        private final int id;

        Operation(String name, int id) {
            this.name = name;
            this.id = id;
        }

        public int id() { return id; }
        public String getSerializedName() { return name; }
    }

    public boolean is(Identifier id) {
        return id.equals(this.id);
    }
}
