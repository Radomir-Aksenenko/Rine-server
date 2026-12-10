package rine.paper.spi;

import org.bukkit.event.Event;
import org.bukkit.event.Listener;
import org.bukkit.plugin.Plugin;
import org.bukkit.plugin.PluginDescriptionFile;
import org.bukkit.plugin.PluginLoader;
import org.bukkit.plugin.RegisteredListener;

import java.io.File;
import java.util.Collections;
import java.util.Map;
import java.util.Set;
import java.util.regex.Pattern;

/** ServiceLoader SPI for `org.bukkit.plugin.PluginLoader` required by `JavaPlugin.DummyPluginLoader`. */
@SuppressWarnings({"deprecation", "removal"})
public final class RineDummyPluginLoader implements PluginLoader {
    @Override public Plugin loadPlugin(File file) { throw new UnsupportedOperationException(); }
    @Override public PluginDescriptionFile getPluginDescription(File file) { throw new UnsupportedOperationException(); }
    @Override public Pattern[] getPluginFileFilters() { return new Pattern[0]; }
    @Override public Map<Class<? extends Event>, Set<RegisteredListener>> createRegisteredListeners(Listener listener, Plugin plugin) { return Collections.emptyMap(); }
    @Override public void enablePlugin(Plugin plugin) {}
    @Override public void disablePlugin(Plugin plugin) {}
}
