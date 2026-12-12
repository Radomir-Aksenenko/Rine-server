package rine.paper;

import java.lang.reflect.InvocationHandler;
import java.lang.reflect.InvocationTargetException;
import java.lang.reflect.Method;
import java.lang.reflect.Proxy;
import java.util.Collections;
import java.util.List;
import java.util.Map;
import java.util.Optional;
import java.util.Set;
import java.util.concurrent.ConcurrentHashMap;

/**
 * High-speed dynamic proxy helper: dispatches implemented methods directly to `delegate`
 * (cached per Method in ConcurrentHashMap) and returns safe non-null defaults for rarely-called
 * Paper interface methods so plugins never crash on unimplemented exotic getters.
 */
public final class Proxies {
    private static final Method NONE;
    private static volatile boolean debugLogging =
        Boolean.getBoolean("rine.debug.proxies")
            || "1".equals(System.getenv("RINE_PLUGIN_DEBUG"))
            || "true".equalsIgnoreCase(System.getenv("RINE_PLUGIN_DEBUG"));
    private static final Set<String> LOGGED_UNIMPLEMENTED = ConcurrentHashMap.newKeySet();

    static {
        try {
            NONE = Object.class.getMethod("getClass");
        } catch (NoSuchMethodException e) {
            throw new ExceptionInInitializerError(e);
        }
    }

    private Proxies() {}

    public static void setDebug(boolean enabled) {
        debugLogging = enabled;
    }

    public static boolean isDebug() {
        return debugLogging;
    }

    public static Set<String> unimplementedCalls() {
        return Collections.unmodifiableSet(LOGGED_UNIMPLEMENTED);
    }

    @SuppressWarnings("unchecked")
    public static <T> T implement(Class<T> iface, Object delegate, Class<?>... extraIfaces) {
        Class<?>[] ifaces = new Class<?>[1 + extraIfaces.length];
        ifaces[0] = iface;
        System.arraycopy(extraIfaces, 0, ifaces, 1, extraIfaces.length);
        Map<Method, Method> cache = new ConcurrentHashMap<>();
        Class<?> dClass = delegate != null ? delegate.getClass() : null;

        InvocationHandler handler = (proxy, method, args) -> {
            if (method.getDeclaringClass() == Object.class) {
                return switch (method.getName()) {
                    case "toString" -> delegate != null ? delegate.toString() : iface.getSimpleName() + "@Rine";
                    case "hashCode" -> System.identityHashCode(proxy);
                    case "equals" -> proxy == args[0];
                    default -> method.invoke(delegate != null ? delegate : proxy, args);
                };
            }
            if (dClass != null) {
                Method target = cache.computeIfAbsent(method, m -> {
                    try {
                        Method found = dClass.getMethod(m.getName(), m.getParameterTypes());
                        found.setAccessible(true);
                        return found;
                    } catch (NoSuchMethodException ignored) {
                        return NONE;
                    }
                });
                if (target != NONE) {
                    try {
                        return target.invoke(delegate, args);
                    } catch (InvocationTargetException ite) {
                        throw ite.getCause() != null ? ite.getCause() : ite;
                    }
                }
            }
            if (method.isDefault()) {
                return InvocationHandler.invokeDefault(proxy, method, args);
            }
            String sig = iface.getSimpleName() + "#" + method.getName();
            if (LOGGED_UNIMPLEMENTED.add(sig) && debugLogging) {
                rine.api.Log.warn("unsupported proxy call: " + iface.getName() + "#" + method.getName()
                    + " -> returning default for " + method.getReturnType().getSimpleName());
            }
            return defaultValue(method.getReturnType());
        };
        ClassLoader cl = (extraIfaces.length > 0 && delegate != null) ? delegate.getClass().getClassLoader() : iface.getClassLoader();
        if (cl == null) cl = Proxies.class.getClassLoader();
        return (T) Proxy.newProxyInstance(cl, ifaces, handler);
    }

    public static Object defaultValue(Class<?> rt) {
        if (rt == void.class || rt == Void.class) return null;
        if (rt == boolean.class || rt == Boolean.class) return Boolean.FALSE;
        if (rt == byte.class || rt == Byte.class) return (byte) 0;
        if (rt == short.class || rt == Short.class) return (short) 0;
        if (rt == int.class || rt == Integer.class) return 0;
        if (rt == long.class || rt == Long.class) return 0L;
        if (rt == float.class || rt == Float.class) return 0.0f;
        if (rt == double.class || rt == Double.class) return 0.0d;
        if (rt == char.class || rt == Character.class) return '\0';
        if (rt == String.class) return "";
        if (rt == List.class || rt == java.util.Collection.class) return Collections.emptyList();
        if (rt == Set.class) return Collections.emptySet();
        if (rt == Map.class) return Collections.emptyMap();
        if (rt == Optional.class) return Optional.empty();
        return null;
    }
}
