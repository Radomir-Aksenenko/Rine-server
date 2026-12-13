package net.minecraft.network.protocol.game;

import net.minecraft.network.FriendlyByteBuf;

import java.util.ArrayList;
import java.util.List;

/** Vanilla 26.3 `net.minecraft.network.protocol.game.VecDelta`. */
public sealed interface VecDelta permits VecDelta.Linear, VecDelta.Stepped {
    VecDelta ZERO = new VecDelta.Linear((short) 0, (short) 0, (short) 0);

    int stepCount();
    boolean hasDeltaX();
    boolean hasDeltaZ();

    static VecDelta read(FriendlyByteBuf input, int stepCount) {
        if (stepCount <= 0) {
            short xa = input.readShort();
            short ya = input.readShort();
            short za = input.readShort();
            return new Linear(xa, ya, za);
        }
        List<Stepped.DeltaStep> steps = new ArrayList<>(stepCount);
        for (int i = 0; i < stepCount; i++) {
            int ticks = input.readVarInt();
            short xa = input.readShort();
            short ya = input.readShort();
            short za = input.readShort();
            steps.add(new Stepped.DeltaStep(xa, ya, za, ticks));
        }
        return new Stepped(steps);
    }

    static void write(FriendlyByteBuf output, VecDelta delta) {
        if (delta instanceof Linear(short xa, short ya, short za)) {
            output.writeShort(xa);
            output.writeShort(ya);
            output.writeShort(za);
        } else if (delta instanceof Stepped(List<Stepped.DeltaStep> steps)) {
            for (Stepped.DeltaStep step : steps) {
                output.writeVarInt(step.ticks());
                output.writeShort(step.xa());
                output.writeShort(step.ya());
                output.writeShort(step.za());
            }
        }
    }

    record Linear(short xa, short ya, short za) implements VecDelta {
        @Override public int stepCount() { return 0; }
        @Override public boolean hasDeltaX() { return xa != 0; }
        @Override public boolean hasDeltaZ() { return za != 0; }
    }

    record Stepped(List<DeltaStep> steps) implements VecDelta {
        @Override public int stepCount() { return steps.size(); }
        @Override public boolean hasDeltaX() { return steps.stream().anyMatch(s -> s.xa() != 0); }
        @Override public boolean hasDeltaZ() { return steps.stream().anyMatch(s -> s.za() != 0); }

        public record DeltaStep(short xa, short ya, short za, int ticks) {}
    }
}
