package net.minecraft.network.chat;

import java.util.UUID;

/** Vanilla 26.3 `net.minecraft.network.chat.RemoteChatSession`. */
public record RemoteChatSession(UUID sessionId, Object profilePublicKey) {
    public record Data(UUID sessionId, Object profilePublicKey) {}
}
