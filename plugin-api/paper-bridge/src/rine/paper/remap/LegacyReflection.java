package rine.paper.remap;

import java.lang.reflect.Field;
import java.lang.reflect.Method;

/**
 * Runtime reflection hooks injected by {@link LegacyPluginRemapper} for plugins
 * calling {@code Class.forName}, {@code ClassLoader.loadClass}, {@code getDeclaredField},
 * or {@code getDeclaredMethod} with versioned CraftBukkit / Spigot NMS names.
 */
public final class LegacyReflection {
    private static final StackWalker WALKER = StackWalker.getInstance(StackWalker.Option.RETAIN_CLASS_REFERENCE);

    private LegacyReflection() {}

    public static Class<?> forName(String name) throws ClassNotFoundException {
        Class<?> caller = WALKER.getCallerClass();
        return Class.forName(LegacyMappings.mapDotName(name), true, caller.getClassLoader());
    }

    public static Class<?> forName(String name, boolean initialize, ClassLoader loader) throws ClassNotFoundException {
        ClassLoader cl = loader != null ? loader : WALKER.getCallerClass().getClassLoader();
        return Class.forName(LegacyMappings.mapDotName(name), initialize, cl);
    }

    public static Class<?> loadClass(ClassLoader loader, String name) throws ClassNotFoundException {
        return loader.loadClass(LegacyMappings.mapDotName(name));
    }

    public static Field getDeclaredField(Class<?> cls, String name) throws NoSuchFieldException {
        try {
            return cls.getDeclaredField(name);
        } catch (NoSuchFieldException ex) {
            Field mapped = LegacyMappings.resolveReflectedField(cls, name);
            if (mapped != null) return mapped;
            throw ex;
        }
    }

    public static Field getField(Class<?> cls, String name) throws NoSuchFieldException {
        try {
            return cls.getField(name);
        } catch (NoSuchFieldException ex) {
            Field mapped = LegacyMappings.resolveReflectedField(cls, name);
            if (mapped != null) return mapped;
            throw ex;
        }
    }

    public static Method getDeclaredMethod(Class<?> cls, String name, Class<?>... params) throws NoSuchMethodException {
        try {
            return cls.getDeclaredMethod(name, params);
        } catch (NoSuchMethodException ex) {
            Method mapped = LegacyMappings.resolveReflectedMethod(cls, name, params);
            if (mapped != null) return mapped;
            throw ex;
        }
    }

    public static Method getMethod(Class<?> cls, String name, Class<?>... params) throws NoSuchMethodException {
        try {
            return cls.getMethod(name, params);
        } catch (NoSuchMethodException ex) {
            Method mapped = LegacyMappings.resolveReflectedMethod(cls, name, params);
            if (mapped != null) return mapped;
            throw ex;
        }
    }
}
