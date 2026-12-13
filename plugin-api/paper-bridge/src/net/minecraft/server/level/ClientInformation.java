package net.minecraft.server.level;

import net.minecraft.world.entity.HumanoidArm;

/** Vanilla 26.3 `net.minecraft.server.level.ClientInformation`. */
public record ClientInformation(
    String language,
    int viewDistance,
    int chatVisibility,
    boolean chatColors,
    int modelCustomisation,
    HumanoidArm mainHand,
    boolean textFilteringEnabled,
    boolean allowsListing
) {
    public static ClientInformation createDefault() {
        return new ClientInformation("en_us", 10, 0, true, 127, HumanoidArm.RIGHT, false, true);
    }
}
