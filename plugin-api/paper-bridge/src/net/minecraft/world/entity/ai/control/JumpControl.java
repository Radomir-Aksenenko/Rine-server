package net.minecraft.world.entity.ai.control;

import net.minecraft.world.entity.Mob;
import rine.paper.NativeBridge;

/** Vanilla 26.3 `net.minecraft.world.entity.ai.control.JumpControl`. */
public class JumpControl {
    private final Mob mob;
    protected boolean jump;

    public JumpControl(Mob mob) {
        this.mob = mob;
    }

    public void jump() {
        this.jump = true;
        if (mob != null && mob.getId() != 0) {
            NativeBridge.pushAction("{\"action\":\"mob_control\",\"entity_id\":" + mob.getId() + ",\"jump\":true}");
        }
    }

    public void tick() {
        this.jump = false;
    }
}
