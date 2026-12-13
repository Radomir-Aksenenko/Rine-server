package net.minecraft.world.entity.ai.navigation;

import net.minecraft.core.BlockPos;
import net.minecraft.world.entity.Entity;
import net.minecraft.world.entity.Mob;
import net.minecraft.world.level.Level;
import net.minecraft.world.level.pathfinder.Node;
import net.minecraft.world.level.pathfinder.Path;
import rine.paper.NativeBridge;

import java.util.List;

/** Vanilla 26.3 `net.minecraft.world.entity.ai.navigation.PathNavigation`. */
public abstract class PathNavigation {
    protected final Mob mob;
    protected final Level level;
    protected Path path;
    protected double speedModifier = 1.0;

    public PathNavigation(Mob mob, Level level) {
        this.mob = mob;
        this.level = level;
    }

    public boolean moveTo(double x, double y, double z, double speedModifier) {
        this.speedModifier = speedModifier;
        BlockPos target = BlockPos.containing(x, y, z);
        this.path = new Path(List.of(new Node(target.getX(), target.getY(), target.getZ())), target, true);
        if (mob != null && mob.getId() != 0) {
            NativeBridge.pushAction("{\"action\":\"mob_control\",\"entity_id\":" + mob.getId()
                + ",\"move_to\":[" + x + "," + y + "," + z + "," + speedModifier + "]}");
        }
        return true;
    }

    public boolean moveTo(Entity entity, double speedModifier) {
        return entity != null && moveTo(entity.getX(), entity.getY(), entity.getZ(), speedModifier);
    }

    public boolean moveTo(Path path, double speedModifier) {
        this.path = path;
        if (path == null) {
            stop();
            return false;
        }
        BlockPos t = path.getTarget();
        return t == null || moveTo(t.getX() + 0.5, t.getY(), t.getZ() + 0.5, speedModifier);
    }

    public void stop() {
        this.path = null;
        if (mob != null && mob.getId() != 0) {
            NativeBridge.pushAction("{\"action\":\"mob_control\",\"entity_id\":" + mob.getId() + ",\"stop_nav\":true}");
        }
    }

    public boolean isDone() { return path == null || path.isDone(); }
    public boolean isInProgress() { return !isDone(); }
    public Path getPath() { return path; }
    public void setSpeedModifier(double speedModifier) { this.speedModifier = speedModifier; }
    public void tick() {}
}
