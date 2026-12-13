package net.minecraft.world.level;

import net.minecraft.core.BlockPos;
import net.minecraft.core.SectionPos;

/** Vanilla 26.3 `net.minecraft.world.level.LevelHeightAccessor`. */
public interface LevelHeightAccessor {
    int getHeight();
    int getMinY();

    default int getMaxY() {
        return getMinY() + getHeight() - 1;
    }

    default int getSectionsCount() {
        return getMaxSectionY() - getMinSectionY() + 1;
    }

    default int getMinSectionY() {
        return SectionPos.blockToSectionCoord(getMinY());
    }

    default int getMaxSectionY() {
        return SectionPos.blockToSectionCoord(getMaxY());
    }

    default boolean isOutsideBuildHeight(BlockPos pos) {
        return isOutsideBuildHeight(pos.getY());
    }

    default boolean isOutsideBuildHeight(int y) {
        return y < getMinY() || y > getMaxY();
    }

    default int getSectionIndex(int y) {
        return getSectionIndexFromSectionY(SectionPos.blockToSectionCoord(y));
    }

    default int getSectionIndexFromSectionY(int sectionY) {
        return sectionY - getMinSectionY();
    }

    default int getSectionYFromSectionIndex(int index) {
        return index + getMinSectionY();
    }
}
