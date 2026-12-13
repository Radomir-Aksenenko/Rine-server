package net.minecraft.network.protocol.game;

/**
 * Exact Vanilla 26.3 (Protocol 777) play packet IDs matching `crates/rine-protocol/src/ids.rs`.
 */
public final class PacketIds {
    private PacketIds() {}

    // Clientbound Play (0..143)
    public static final int C_BUNDLE_DELIMITER = 0;
    public static final int C_ADD_ENTITY = 1;
    public static final int C_ANIMATE = 2;
    public static final int C_BLOCK_DESTRUCTION = 5;
    public static final int C_BLOCK_EVENT = 7;
    public static final int C_BLOCK_UPDATE = 8;
    public static final int C_BOSS_EVENT = 9;
    public static final int C_CONTAINER_CLOSE = 17;
    public static final int C_CONTAINER_SET_CONTENT = 18;
    public static final int C_CONTAINER_SET_SLOT = 20;
    public static final int C_CUSTOM_PAYLOAD = 24;
    public static final int C_DAMAGE_EVENT = 25;
    public static final int C_DISCONNECT = 32;
    public static final int C_ENTITY_EVENT = 34;
    public static final int C_EXPLODE = 36;
    public static final int C_FORGET_LEVEL_CHUNK = 38;
    public static final int C_GAME_EVENT = 39;
    public static final int C_HURT_ANIMATION = 43;
    public static final int C_KEEP_ALIVE = 45;
    public static final int C_LEVEL_CHUNK_WITH_LIGHT = 46;
    public static final int C_LEVEL_EVENT = 47;
    public static final int C_LEVEL_PARTICLES = 48;
    public static final int C_MOVE_ENTITY_POS = 54;
    public static final int C_MOVE_ENTITY_POS_ROT = 55;
    public static final int C_MOVE_ENTITY_ROT = 57;
    public static final int C_OPEN_SCREEN = 60;
    public static final int C_PLAYER_ABILITIES = 65;
    public static final int C_PLAYER_INFO_REMOVE = 70;
    public static final int C_PLAYER_INFO_UPDATE = 71;
    public static final int C_PLAYER_POSITION = 73;
    public static final int C_REMOVE_ENTITIES = 78;
    public static final int C_REMOVE_MOB_EFFECT = 79;
    public static final int C_RESPAWN = 84;
    public static final int C_ROTATE_HEAD = 85;
    public static final int C_SECTION_BLOCKS_UPDATE = 86;
    public static final int C_SET_ACTION_BAR_TEXT = 89;
    public static final int C_SET_ENTITY_DATA = 101;
    public static final int C_SET_ENTITY_MOTION = 103;
    public static final int C_SET_EQUIPMENT = 104;
    public static final int C_SET_EXPERIENCE = 105;
    public static final int C_SET_HEALTH = 106;
    public static final int C_SET_HELD_SLOT = 107;
    public static final int C_SET_PASSENGERS = 109;
    public static final int C_SET_SUBTITLE_TEXT = 114;
    public static final int C_SET_TIME = 115;
    public static final int C_SET_TITLE_TEXT = 116;
    public static final int C_SET_TITLES_ANIMATION = 117;
    public static final int C_SOUND = 119;
    public static final int C_SWING_ANIMATION = 123;
    public static final int C_SYSTEM_CHAT = 124;
    public static final int C_TAB_LIST = 125;
    public static final int C_TELEPORT_ENTITY = 128;
    public static final int C_UPDATE_ATTRIBUTES = 134;
    public static final int C_UPDATE_MOB_EFFECT = 135;

    // Serverbound Play (0..68)
    public static final int S_ACCEPT_TELEPORTATION = 0;
    public static final int S_ATTACK = 1;
    public static final int S_CHAT_COMMAND = 7;
    public static final int S_CHAT = 9;
    public static final int S_CLIENT_COMMAND = 12;
    public static final int S_CONTAINER_CLICK = 18;
    public static final int S_CONTAINER_CLOSE = 19;
    public static final int S_CUSTOM_PAYLOAD = 22;
    public static final int S_INTERACT = 26;
    public static final int S_KEEP_ALIVE = 28;
    public static final int S_MOVE_PLAYER_POS = 30;
    public static final int S_MOVE_PLAYER_POS_ROT = 31;
    public static final int S_MOVE_PLAYER_ROT = 32;
    public static final int S_MOVE_PLAYER_STATUS_ONLY = 33;
    public static final int S_PLAYER_ACTION = 41;
    public static final int S_PLAYER_COMMAND = 42;
    public static final int S_PUNCH = 46;
    public static final int S_SET_CARRIED_ITEM = 54;
    public static final int S_USE_ITEM_ON = 66;
    public static final int S_USE_ITEM = 67;
    public static final int S_CUSTOM_CLICK_ACTION = 68;
}
