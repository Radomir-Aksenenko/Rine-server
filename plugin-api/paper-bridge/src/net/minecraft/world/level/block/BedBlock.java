package net.minecraft.world.level.block;

import net.minecraft.core.Direction;
import net.minecraft.world.level.block.state.properties.BedPart;
import net.minecraft.world.level.block.state.properties.EnumProperty;

/** Vanilla 26.3 `net.minecraft.world.level.block.BedBlock`. */
public class BedBlock extends Block {
    public static final EnumProperty<Direction> FACING = EnumProperty.create(
        "facing", Direction.class, Direction.NORTH, Direction.EAST, Direction.SOUTH, Direction.WEST
    );
    public static final EnumProperty<BedPart> PART = EnumProperty.create("part", BedPart.class);

    public BedBlock(String id) {
        super(id);
    }
}
