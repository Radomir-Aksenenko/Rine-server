package net.minecraft.world.level;

/** Vanilla 26.3 `net.minecraft.world.level.GameType`. */
public enum GameType {
    SURVIVAL(0, "survival"),
    CREATIVE(1, "creative"),
    ADVENTURE(2, "adventure"),
    SPECTATOR(3, "spectator");

    public static final GameType DEFAULT_MODE = SURVIVAL;

    private static final GameType[] BY_ID = values();
    private final int id;
    private final String name;

    GameType(int id, String name) {
        this.id = id;
        this.name = name;
    }

    public int getId() { return id; }
    public String getName() { return name; }
    public String getSerializedName() { return name; }
    public boolean isCreative() { return this == CREATIVE; }
    public boolean isSurvival() { return this == SURVIVAL || this == ADVENTURE; }

    public static GameType byId(int id) {
        return (id >= 0 && id < BY_ID.length) ? BY_ID[id] : DEFAULT_MODE;
    }
}
