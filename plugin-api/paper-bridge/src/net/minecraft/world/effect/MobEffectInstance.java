package net.minecraft.world.effect;

import net.minecraft.core.Holder;

/** Vanilla 26.3 `net.minecraft.world.effect.MobEffectInstance`. */
public class MobEffectInstance {
    private final Holder<MobEffect> effect;
    private int duration;
    private int amplifier;

    public MobEffectInstance(Holder<MobEffect> effect, int duration, int amplifier) {
        this.effect = effect;
        this.duration = duration;
        this.amplifier = amplifier;
    }

    public Holder<MobEffect> getEffect() { return effect; }
    public int getDuration() { return duration; }
    public int getAmplifier() { return amplifier; }
}
