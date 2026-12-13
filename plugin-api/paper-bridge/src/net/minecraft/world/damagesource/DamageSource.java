package net.minecraft.world.damagesource;

/** Minimal Vanilla 26.3 `net.minecraft.world.damagesource.DamageSource`. */
public class DamageSource {
    private final String msgId;

    public DamageSource(String msgId) {
        this.msgId = msgId == null ? "generic" : msgId;
    }

    public String getMsgId() {
        return msgId;
    }
}
