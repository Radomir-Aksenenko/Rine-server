package rine.paper;

import io.papermc.paper.plugin.configuration.PluginMeta;
import io.papermc.paper.plugin.provider.classloader.ConfiguredPluginClassLoader;
import io.papermc.paper.plugin.provider.classloader.PluginClassLoaderGroup;
import org.bukkit.plugin.PluginDescriptionFile;
import org.bukkit.plugin.java.JavaPlugin;
import rine.paper.spi.RineClassLoaderStorage;

import java.io.File;
import java.lang.reflect.Method;
import java.net.MalformedURLException;
import java.net.URL;
import java.net.URLClassLoader;
import java.util.logging.Logger;

/**
 * Paper 26.3 `ConfiguredPluginClassLoader` for loading real `JavaPlugin` JARs
 * with cross-plugin class resolution via `RineClassLoaderStorage`.
 */
public final class RinePluginClassLoader extends URLClassLoader implements ConfiguredPluginClassLoader {
    private final PluginDescriptionFile description;
    private final File dataFolder;
    private final File file;
    private final RineServer server;
    private final PluginClassLoaderGroup group;
    private JavaPlugin plugin;

    public RinePluginClassLoader(
        ClassLoader parent,
        PluginDescriptionFile description,
        File dataFolder,
        File file,
        RineServer server
    ) throws MalformedURLException {
        this(parent, description, dataFolder, file, server, java.util.List.of());
    }

    public RinePluginClassLoader(
        ClassLoader parent,
        PluginDescriptionFile description,
        File dataFolder,
        File file,
        RineServer server,
        java.util.List<URL> libraryUrls
    ) throws MalformedURLException {
        super(combineUrls(file, libraryUrls), parent);
        this.description = description;
        this.dataFolder = dataFolder;
        this.file = file;
        this.server = server;
        this.group = RineClassLoaderStorage.registerLoader(this);
    }

    private static URL[] combineUrls(File jarFile, java.util.List<URL> libs) throws MalformedURLException {
        int n = libs == null ? 0 : libs.size();
        URL[] urls = new URL[1 + n];
        urls[0] = jarFile.toURI().toURL();
        for (int i = 0; i < n; i++) urls[1 + i] = libs.get(i);
        return urls;
    }

    @Override
    public PluginMeta getConfiguration() {
        return description;
    }

    @Override
    public Class<?> loadClass(String name, boolean resolve, boolean checkGlobal, boolean checkLibraries) throws ClassNotFoundException {
        try {
            Class<?> c = super.loadClass(name, resolve);
            if (c != null) return c;
        } catch (ClassNotFoundException ignored) {
        }
        if (checkGlobal) {
            Class<?> other = RineClassLoaderStorage.findAcrossPlugins(name, this);
            if (other != null) return other;
        }
        throw new ClassNotFoundException(name);
    }

    @Override
    protected Class<?> findClass(String name) throws ClassNotFoundException {
        try {
            return super.findClass(name);
        } catch (ClassNotFoundException e) {
            Class<?> other = RineClassLoaderStorage.findAcrossPlugins(name, this);
            if (other != null) return other;
            throw e;
        }
    }

    @Override
    public void init(JavaPlugin plugin) {
        this.plugin = plugin;
        try {
            Method initMethod = null;
            for (Method m : JavaPlugin.class.getDeclaredMethods()) {
                if (m.getName().equals("init") && m.getParameterCount() == 6) {
                    initMethod = m;
                    break;
                }
            }
            if (initMethod != null) {
                initMethod.setAccessible(true);
                Class<?>[] pt = initMethod.getParameterTypes();
                // Paper 26.3 JavaPlugin.init(Server, PluginMeta, File dataFolder, File file, ClassLoader, PluginDescriptionFile)
                // or (PluginLoader, Server, PluginDescriptionFile, File, File, ClassLoader)
                if (pt[0] == org.bukkit.Server.class) {
                    initMethod.invoke(plugin, server.asBukkit(), description, dataFolder, file, this, description);
                } else {
                    initMethod.invoke(plugin, null, server.asBukkit(), description, dataFolder, file, this);
                }
            }
        } catch (Throwable t) {
            throw new RuntimeException("Failed to initialize JavaPlugin " + description.getName(), t);
        }
    }

    @Override
    public JavaPlugin getPlugin() {
        return plugin;
    }

    @Override
    public PluginClassLoaderGroup getGroup() {
        return group;
    }
}
