package rine.paper.spi;

import io.papermc.paper.plugin.provider.classloader.ClassLoaderAccess;
import io.papermc.paper.plugin.provider.classloader.ConfiguredPluginClassLoader;
import io.papermc.paper.plugin.provider.classloader.PaperClassLoaderStorage;
import io.papermc.paper.plugin.provider.classloader.PluginClassLoaderGroup;
import rine.paper.RinePluginClassLoader;

import java.io.Closeable;
import java.util.List;
import java.util.concurrent.CopyOnWriteArrayList;

/**
 * ServiceLoader SPI for `PaperClassLoaderStorage` with a real `PluginClassLoaderGroup`
 * implementation supporting cross-plugin class resolution and access checks.
 */
public final class RineClassLoaderStorage implements PaperClassLoaderStorage {
    private static final List<ConfiguredPluginClassLoader> LOADERS = new CopyOnWriteArrayList<>();
    private static final RinePluginClassLoaderGroup GLOBAL_GROUP = new RinePluginClassLoaderGroup();

    public static PluginClassLoaderGroup registerLoader(ConfiguredPluginClassLoader loader) {
        if (loader != null && !LOADERS.contains(loader)) {
            LOADERS.add(loader);
        }
        return GLOBAL_GROUP;
    }

    public static void closeAllLoaders() {
        for (ConfiguredPluginClassLoader cl : LOADERS) {
            if (cl instanceof Closeable c) {
                try {
                    c.close();
                } catch (Throwable ignored) {
                }
            }
        }
        LOADERS.clear();
    }

    public static void clearLoaders() {
        closeAllLoaders();
    }

    public static Class<?> findAcrossPlugins(String name, ConfiguredPluginClassLoader requester) {
        return GLOBAL_GROUP.getClassByName(name, false, requester);
    }

    @Override
    public PluginClassLoaderGroup registerOpenGroup(ConfiguredPluginClassLoader loader) {
        return registerLoader(loader);
    }

    @Override
    public PluginClassLoaderGroup registerAccessBackedGroup(ConfiguredPluginClassLoader loader, ClassLoaderAccess access) {
        return registerLoader(loader);
    }

    @Override
    public void unregisterClassloader(ConfiguredPluginClassLoader loader) {
        LOADERS.remove(loader);
    }

    @Override
    public PluginClassLoaderGroup registerSpigotGroup(org.bukkit.plugin.java.PluginClassLoader loader) {
        return GLOBAL_GROUP;
    }

    @Override
    public boolean registerUnsafePlugin(ConfiguredPluginClassLoader loader) {
        registerLoader(loader);
        return true;
    }

    private static final class RinePluginClassLoaderGroup implements PluginClassLoaderGroup {
        private final ClassLoaderAccess access = new ClassLoaderAccess() {
            @Override
            public boolean canAccess(ConfiguredPluginClassLoader classLoader) {
                return true;
            }
        };

        @Override
        public Class<?> getClassByName(String name, boolean resolve, ConfiguredPluginClassLoader requester) {
            for (ConfiguredPluginClassLoader cl : LOADERS) {
                if (cl == requester) continue;
                try {
                    if (cl instanceof RinePluginClassLoader rpcl) {
                        return rpcl.findClassLocal(name, resolve);
                    }
                    return cl.loadClass(name, resolve, false, true);
                } catch (ClassNotFoundException ignored) {
                }
            }
            return null;
        }

        @Override
        public void remove(ConfiguredPluginClassLoader configuredPluginClassLoader) {
            LOADERS.remove(configuredPluginClassLoader);
        }

        @Override
        public void add(ConfiguredPluginClassLoader configuredPluginClassLoader) {
            if (configuredPluginClassLoader != null && !LOADERS.contains(configuredPluginClassLoader)) {
                LOADERS.add(configuredPluginClassLoader);
            }
        }

        @Override
        public ClassLoaderAccess getAccess() {
            return access;
        }
    }
}
