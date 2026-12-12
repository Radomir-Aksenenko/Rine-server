package rine.paper;

import net.kyori.adventure.text.Component;
import org.bukkit.scoreboard.Criteria;
import org.bukkit.scoreboard.DisplaySlot;
import org.bukkit.scoreboard.Objective;
import org.bukkit.scoreboard.Score;
import org.bukkit.scoreboard.Scoreboard;
import org.bukkit.scoreboard.ScoreboardManager;
import org.bukkit.scoreboard.Team;

import java.util.Collections;
import java.util.HashSet;
import java.util.Map;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;

/**
 * In-memory Bukkit/Paper `ScoreboardManager`, `Scoreboard`, `Objective`, `Score`, and `Team`.
 */
@SuppressWarnings("deprecation")
public final class RineScoreboardManager {
    private final Scoreboard mainScoreboard = createScoreboard();
    private final ScoreboardManager bukkit = Proxies.implement(ScoreboardManager.class, this);

    public ScoreboardManager asBukkit() {
        return bukkit;
    }

    public Scoreboard getMainScoreboard() {
        return mainScoreboard;
    }

    public Scoreboard getNewScoreboard() {
        return createScoreboard();
    }

    private static Scoreboard createScoreboard() {
        return new RineScoreboard().bukkit;
    }

    private static final class RineScoreboard {
        private final Map<String, RineObjective> objectives = new ConcurrentHashMap<>();
        private final Map<String, RineTeam> teams = new ConcurrentHashMap<>();
        private final Scoreboard bukkit = Proxies.implement(Scoreboard.class, this);

        public Objective registerNewObjective(String name, String criteria) {
            return registerNewObjective(name, criteria, name);
        }

        public Objective registerNewObjective(String name, String criteria, String displayName) {
            RineObjective obj = new RineObjective(this, name, criteria, displayName);
            objectives.put(name, obj);
            return obj.bukkit;
        }

        public Objective registerNewObjective(String name, Criteria criteria, Component displayName) {
            String crit = criteria != null ? criteria.getName() : "dummy";
            String disp = displayName != null ? RineJson.componentToPlain(displayName) : name;
            return registerNewObjective(name, crit, disp);
        }

        public Objective getObjective(String name) {
            RineObjective o = name == null ? null : objectives.get(name);
            return o != null ? o.bukkit : null;
        }

        public Objective getObjective(DisplaySlot slot) {
            for (RineObjective o : objectives.values()) {
                if (o.displaySlot == slot) return o.bukkit;
            }
            return null;
        }

        public Set<Objective> getObjectives() {
            Set<Objective> out = new HashSet<>();
            for (RineObjective o : objectives.values()) out.add(o.bukkit);
            return out;
        }

        public Team registerNewTeam(String name) {
            RineTeam t = new RineTeam(this, name);
            teams.put(name, t);
            return t.bukkit;
        }

        public Team getTeam(String name) {
            RineTeam t = name == null ? null : teams.get(name);
            return t != null ? t.bukkit : null;
        }

        public Set<Team> getTeams() {
            Set<Team> out = new HashSet<>();
            for (RineTeam t : teams.values()) out.add(t.bukkit);
            return out;
        }

        public Team getEntryTeam(String entry) {
            if (entry == null) return null;
            for (RineTeam t : teams.values()) {
                if (t.entries.contains(entry)) return t.bukkit;
            }
            return null;
        }

        public void clearSlot(DisplaySlot slot) {
            for (RineObjective o : objectives.values()) {
                if (o.displaySlot == slot) o.displaySlot = null;
            }
        }
    }

    private static final class RineObjective {
        private final RineScoreboard board;
        private final String name;
        private final String criteria;
        private String displayName;
        private DisplaySlot displaySlot;
        private final Map<String, Integer> scores = new ConcurrentHashMap<>();
        private final Objective bukkit = Proxies.implement(Objective.class, this);

        RineObjective(RineScoreboard board, String name, String criteria, String displayName) {
            this.board = board;
            this.name = name;
            this.criteria = criteria == null ? "dummy" : criteria;
            this.displayName = displayName == null ? name : displayName;
            pushObjective(0);
        }

        private Integer slotId(DisplaySlot slot) {
            if (slot == null) return null;
            return switch (slot) {
                case PLAYER_LIST -> 0;
                case SIDEBAR -> 1;
                case BELOW_NAME -> 2;
                default -> 1;
            };
        }

        private void pushObjective(int mode) {
            String dj = RineJson.componentToJson(Component.text(displayName));
            Integer sl = slotId(displaySlot);
            if (sl != null) {
                NativeBridge.pushAction(RineJson.action("scoreboard_objective",
                    "name", name, "mode", mode, "display_json", dj, "display_slot", sl));
            } else {
                NativeBridge.pushAction(RineJson.action("scoreboard_objective",
                    "name", name, "mode", mode, "display_json", dj));
            }
        }

        public String getName() { return name; }
        public String getDisplayName() { return displayName; }
        public void setDisplayName(String displayName) {
            this.displayName = displayName == null ? "" : displayName;
            pushObjective(2);
        }
        public Component displayName() { return Component.text(displayName); }
        public void displayName(Component c) {
            this.displayName = c == null ? "" : RineJson.componentToPlain(c);
            pushObjective(2);
        }
        public String getCriteria() { return criteria; }
        public Scoreboard getScoreboard() { return board.bukkit; }
        public DisplaySlot getDisplaySlot() { return displaySlot; }
        public void setDisplaySlot(DisplaySlot slot) {
            this.displaySlot = slot;
            pushObjective(2);
        }
        public void unregister() {
            board.objectives.remove(name);
            pushObjective(1);
        }

        public Score getScore(String entry) {
            return Proxies.implement(Score.class, new Object() {
                public String getEntry() { return entry; }
                public Objective getObjective() { return bukkit; }
                public Scoreboard getScoreboard() { return board.bukkit; }
                public int getScore() { return scores.getOrDefault(entry, 0); }
                public void setScore(int score) {
                    scores.put(entry, score);
                    NativeBridge.pushAction(RineJson.action("scoreboard_score",
                        "holder", entry, "objective", name, "score", score));
                }
                public boolean isScoreSet() { return scores.containsKey(entry); }
                public void resetScore() {
                    scores.remove(entry);
                    NativeBridge.pushAction(RineJson.action("scoreboard_score",
                        "holder", entry, "objective", name));
                }
            });
        }
    }

    private static final class RineTeam {
        private final RineScoreboard board;
        private final String name;
        private String displayName;
        private String prefix = "";
        private String suffix = "";
        private final Set<String> entries = ConcurrentHashMap.newKeySet();
        private final Team bukkit = Proxies.implement(Team.class, this);

        RineTeam(RineScoreboard board, String name) {
            this.board = board;
            this.name = name;
            this.displayName = name;
            pushTeam(0, null);
        }

        private void pushTeam(int mode, String entry) {
            if (entry != null) {
                NativeBridge.pushAction(RineJson.action("scoreboard_team",
                    "name", name, "mode", mode,
                    "display_json", RineJson.componentToJson(Component.text(displayName)),
                    "prefix_json", RineJson.componentToJson(Component.text(prefix)),
                    "suffix_json", RineJson.componentToJson(Component.text(suffix)),
                    "entries", java.util.List.of(entry)));
            } else {
                NativeBridge.pushAction(RineJson.action("scoreboard_team",
                    "name", name, "mode", mode,
                    "display_json", RineJson.componentToJson(Component.text(displayName)),
                    "prefix_json", RineJson.componentToJson(Component.text(prefix)),
                    "suffix_json", RineJson.componentToJson(Component.text(suffix))));
            }
        }

        public String getName() { return name; }
        public String getDisplayName() { return displayName; }
        public void setDisplayName(String d) { this.displayName = d == null ? "" : d; pushTeam(2, null); }
        public Component displayName() { return Component.text(displayName); }
        public void displayName(Component d) { this.displayName = d == null ? "" : RineJson.componentToPlain(d); pushTeam(2, null); }
        public String getPrefix() { return prefix; }
        public void setPrefix(String p) { this.prefix = p == null ? "" : p; pushTeam(2, null); }
        public Component prefix() { return Component.text(prefix); }
        public void prefix(Component p) { this.prefix = p == null ? "" : RineJson.componentToPlain(p); pushTeam(2, null); }
        public String getSuffix() { return suffix; }
        public void setSuffix(String s) { this.suffix = s == null ? "" : s; pushTeam(2, null); }
        public Component suffix() { return Component.text(suffix); }
        public void suffix(Component s) { this.suffix = s == null ? "" : RineJson.componentToPlain(s); pushTeam(2, null); }
        public void addEntry(String entry) {
            if (entry != null && entries.add(entry)) pushTeam(3, entry);
        }
        public boolean removeEntry(String entry) {
            boolean removed = entry != null && entries.remove(entry);
            if (removed) pushTeam(4, entry);
            return removed;
        }
        public boolean hasEntry(String entry) { return entry != null && entries.contains(entry); }
        public Set<String> getEntries() { return Collections.unmodifiableSet(entries); }
        public int getSize() { return entries.size(); }
        public Scoreboard getScoreboard() { return board.bukkit; }
        public void unregister() { board.teams.remove(name); pushTeam(1, null); }
    }
}
