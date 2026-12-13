package net.minecraft.world.entity;

import java.util.List;

/** Vanilla 26.3 `net.minecraft.world.entity.EquipmentSlot`. */
public enum EquipmentSlot {
    MAINHAND(Type.HAND, 0, 0, "mainhand"),
    OFFHAND(Type.HAND, 1, 5, "offhand"),
    FEET(Type.HUMANOID_ARMOR, 0, 1, "feet"),
    LEGS(Type.HUMANOID_ARMOR, 1, 2, "legs"),
    CHEST(Type.HUMANOID_ARMOR, 2, 3, "chest"),
    HEAD(Type.HUMANOID_ARMOR, 3, 4, "head"),
    BODY(Type.ANIMAL_ARMOR, 0, 6, "body"),
    SADDLE(Type.SADDLE, 0, 7, "saddle");

    public enum Type {
        HAND,
        HUMANOID_ARMOR,
        ANIMAL_ARMOR,
        SADDLE
    }

    public static final List<EquipmentSlot> VALUES = List.of(values());

    private final Type type;
    private final int index;
    private final int id;
    private final String name;

    EquipmentSlot(Type type, int index, int id, String name) {
        this.type = type;
        this.index = index;
        this.id = id;
        this.name = name;
    }

    public Type getType() { return type; }
    public int getIndex() { return index; }
    public int getIndex(int base) { return base + index; }
    public int getId() { return id; }
    public String getName() { return name; }
}
