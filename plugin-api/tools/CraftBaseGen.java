import java.io.File;
import java.lang.reflect.GenericArrayType;
import java.lang.reflect.Method;
import java.lang.reflect.Modifier;
import java.lang.reflect.ParameterizedType;
import java.lang.reflect.Type;
import java.lang.reflect.TypeVariable;
import java.lang.reflect.WildcardType;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.HashSet;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * Generates thin forwarding base classes (`CraftServerBase`, `CraftWorldBase`, `CraftPlayerBase`,
 * `CraftChunkBase`, `CraftBlockBase`) from the official `paper-api-26.3.jar` interfaces so
 * `org.bukkit.craftbukkit.*` classes are genuine concrete Bukkit implementations without hand-writing
 * 1,000+ stub methods.
 */
public final class CraftBaseGen {
    public static void main(String[] args) throws Exception {
        File outDir = new File(args[0]);
        generate(outDir, "org.bukkit.craftbukkit", "CraftServerBase", org.bukkit.Server.class, null);
        generate(outDir, "org.bukkit.craftbukkit", "CraftWorldBase", org.bukkit.World.class, null);
        generate(outDir, "org.bukkit.craftbukkit.entity", "CraftEntityBase", org.bukkit.entity.Entity.class, null);
        generate(outDir, "org.bukkit.craftbukkit.entity", "CraftLivingEntityBase", org.bukkit.entity.LivingEntity.class, "org.bukkit.craftbukkit.entity.CraftEntity");
        generate(outDir, "org.bukkit.craftbukkit.entity", "CraftArmorStandBase", org.bukkit.entity.ArmorStand.class, "org.bukkit.craftbukkit.entity.CraftLivingEntity");
        generate(outDir, "org.bukkit.craftbukkit.entity", "CraftShulkerBase", org.bukkit.entity.Shulker.class, "org.bukkit.craftbukkit.entity.CraftLivingEntity");
        generate(outDir, "org.bukkit.craftbukkit.entity", "CraftAreaEffectCloudBase", org.bukkit.entity.AreaEffectCloud.class, "org.bukkit.craftbukkit.entity.CraftEntity");
        generate(outDir, "org.bukkit.craftbukkit.entity", "CraftProjectileBase", org.bukkit.entity.Projectile.class, "org.bukkit.craftbukkit.entity.CraftEntity");
        generate(outDir, "org.bukkit.craftbukkit.entity", "CraftMobBase", org.bukkit.entity.Mob.class, "org.bukkit.craftbukkit.entity.CraftLivingEntity");
        generate(outDir, "org.bukkit.craftbukkit.entity", "CraftCreatureBase", org.bukkit.entity.Creature.class, "org.bukkit.craftbukkit.entity.CraftMob");
        generate(outDir, "org.bukkit.craftbukkit.entity", "CraftMonsterBase", org.bukkit.entity.Monster.class, "org.bukkit.craftbukkit.entity.CraftCreature");
        generate(outDir, "org.bukkit.craftbukkit.entity", "CraftAgeableBase", org.bukkit.entity.Ageable.class, "org.bukkit.craftbukkit.entity.CraftCreature");
        generate(outDir, "org.bukkit.craftbukkit.entity", "CraftAnimalsBase", org.bukkit.entity.Animals.class, "org.bukkit.craftbukkit.entity.CraftAgeable");
        generate(outDir, "org.bukkit.craftbukkit.entity", "CraftVillagerBase", org.bukkit.entity.Villager.class, "org.bukkit.craftbukkit.entity.CraftAgeable");
        generate(outDir, "org.bukkit.craftbukkit.entity", "CraftZombieBase", org.bukkit.entity.Zombie.class, "org.bukkit.craftbukkit.entity.CraftMonster");
        generate(outDir, "org.bukkit.craftbukkit.entity", "CraftSkeletonBase", org.bukkit.entity.Skeleton.class, "org.bukkit.craftbukkit.entity.CraftMonster");
        generate(outDir, "org.bukkit.craftbukkit.entity", "CraftCreeperBase", org.bukkit.entity.Creeper.class, "org.bukkit.craftbukkit.entity.CraftMonster");
        generate(outDir, "org.bukkit.craftbukkit.entity", "CraftPlayerBase", org.bukkit.entity.Player.class, "org.bukkit.craftbukkit.entity.CraftLivingEntity");
        generate(outDir, "org.bukkit.craftbukkit", "CraftChunkBase", org.bukkit.Chunk.class, null);
        generate(outDir, "org.bukkit.craftbukkit.block", "CraftBlockBase", org.bukkit.block.Block.class, null);
    }

    private static void generate(File outDir, String pkg, String clsName, Class<?> iface, String superClass) throws Exception {
        // Deduplicate methods by erased signature, preferring most specific return type
        Map<String, Method> methods = new LinkedHashMap<>();
        List<Method> all = new ArrayList<>();
        for (Method m : iface.getMethods()) {
            if (Modifier.isStatic(m.getModifiers()) || m.isBridge() || m.isSynthetic()) continue;
            if (m.getDeclaringClass() == Object.class) continue;
            all.add(m);
        }
        all.sort(Comparator.comparing(Method::getName).thenComparingInt(Method::getParameterCount));
        for (Method m : all) {
            String key = erasedSignature(m);
            Method prev = methods.get(key);
            if (prev == null || prev.getReturnType().isAssignableFrom(m.getReturnType())) {
                methods.put(key, m);
            }
        }

        StringBuilder sb = new StringBuilder();
        sb.append("package ").append(pkg).append(";\n\n");
        sb.append("@SuppressWarnings({\"all\", \"deprecation\", \"unchecked\", \"rawtypes\"})\n");
        sb.append("public abstract class ").append(clsName);
        if (superClass != null) {
            sb.append(" extends ").append(superClass);
        }
        sb.append(" implements ").append(iface.getCanonicalName()).append(" {\n");
        String delegateField = (superClass != null)
            ? Character.toLowerCase(clsName.charAt(0)) + clsName.substring(1) + "Delegate"
            : "delegate";
        sb.append("    protected final ").append(iface.getCanonicalName()).append(" ").append(delegateField).append(";\n\n");
        if (superClass != null) {
            sb.append("    protected ").append(clsName).append("(").append(iface.getCanonicalName()).append(" delegate, net.minecraft.world.entity.Entity entity) {\n");
            sb.append("        super(delegate, entity);\n");
            sb.append("        this.").append(delegateField).append(" = delegate;\n");
            sb.append("    }\n\n");
        } else {
            sb.append("    protected ").append(clsName).append("(").append(iface.getCanonicalName()).append(" delegate) {\n");
            sb.append("        this.").append(delegateField).append(" = delegate;\n");
            sb.append("    }\n\n");
        }

        for (Method m : methods.values()) {
            // Type parameters
            sb.append("    @Override public ");
            TypeVariable<Method>[] tvs = m.getTypeParameters();
            Set<String> mtvNames = new HashSet<>();
            for (TypeVariable<Method> tv : tvs) mtvNames.add(tv.getName());
            if (tvs.length > 0) {
                sb.append("<");
                for (int i = 0; i < tvs.length; i++) {
                    if (i > 0) sb.append(", ");
                    sb.append(tvs[i].getName());
                    Type[] bounds = tvs[i].getBounds();
                    if (bounds.length > 0 && !(bounds.length == 1 && bounds[0] == Object.class)) {
                        sb.append(" extends ");
                        for (int b = 0; b < bounds.length; b++) {
                            if (b > 0) sb.append(" & ");
                            sb.append(typeToJava(bounds[b], mtvNames));
                        }
                    }
                }
                sb.append("> ");
            }
            sb.append(typeToJava(m.getGenericReturnType(), mtvNames)).append(" ");
            sb.append(m.getName()).append("(");
            Type[] pts = m.getGenericParameterTypes();
            for (int i = 0; i < pts.length; i++) {
                if (i > 0) sb.append(", ");
                if (i == pts.length - 1 && m.isVarArgs() && pts[i] instanceof GenericArrayType gat) {
                    sb.append(typeToJava(gat.getGenericComponentType(), mtvNames)).append("... p").append(i);
                } else if (i == pts.length - 1 && m.isVarArgs() && pts[i] instanceof Class<?> cl && cl.isArray()) {
                    sb.append(typeToJava(cl.getComponentType(), mtvNames)).append("... p").append(i);
                } else {
                    sb.append(typeToJava(pts[i], mtvNames)).append(" p").append(i);
                }
            }
            sb.append(")");
            Class<?>[] exs = m.getExceptionTypes();
            if (exs.length > 0) {
                sb.append(" throws ");
                for (int i = 0; i < exs.length; i++) {
                    if (i > 0) sb.append(", ");
                    sb.append(exs[i].getCanonicalName());
                }
            }
            sb.append(" { ");
            if (m.getReturnType() != void.class) sb.append("return ");
            sb.append(delegateField).append(".").append(m.getName()).append("(");
            for (int i = 0; i < pts.length; i++) {
                if (i > 0) sb.append(", ");
                sb.append("p").append(i);
            }
            sb.append("); }\n");
        }
        sb.append("}\n");

        File pkgDir = new File(outDir, pkg.replace('.', '/'));
        pkgDir.mkdirs();
        File outFile = new File(pkgDir, clsName + ".java");
        Files.writeString(outFile.toPath(), sb.toString(), StandardCharsets.UTF_8);
    }

    private static String erasedSignature(Method m) {
        StringBuilder sb = new StringBuilder(m.getName()).append('(');
        for (Class<?> pt : m.getParameterTypes()) {
            sb.append(pt.getName()).append(';');
        }
        return sb.append(')').toString();
    }

    private static String typeToJava(Type t, Set<String> mtvNames) {
        if (t instanceof Class<?> c) {
            if (c.isArray()) return typeToJava(c.getComponentType(), mtvNames) + "[]";
            return c.getCanonicalName();
        }
        if (t instanceof ParameterizedType pt) {
            StringBuilder sb = new StringBuilder();
            Type owner = pt.getOwnerType();
            Class<?> raw = (Class<?>) pt.getRawType();
            if (owner instanceof ParameterizedType) {
                sb.append(typeToJava(owner, mtvNames)).append('.').append(raw.getSimpleName());
            } else {
                sb.append(raw.getCanonicalName());
            }
            Type[] args = pt.getActualTypeArguments();
            boolean hasFreeClassVar = false;
            for (Type a : args) {
                if (containsFreeTypeVar(a, mtvNames)) {
                    hasFreeClassVar = true;
                    break;
                }
            }
            if (args.length > 0 && !hasFreeClassVar) {
                sb.append('<');
                for (int i = 0; i < args.length; i++) {
                    if (i > 0) sb.append(", ");
                    sb.append(typeToJava(args[i], mtvNames));
                }
                sb.append('>');
            }
            return sb.toString();
        }
        if (t instanceof GenericArrayType gat) {
            return typeToJava(gat.getGenericComponentType(), mtvNames) + "[]";
        }
        if (t instanceof TypeVariable<?> tv) {
            if (mtvNames.contains(tv.getName())) return tv.getName();
            Type[] bounds = tv.getBounds();
            if (bounds.length > 0 && bounds[0] instanceof Class<?> bc) return bc.getCanonicalName();
            return "java.lang.Object";
        }
        if (t instanceof WildcardType wt) {
            Type[] lower = wt.getLowerBounds();
            if (lower.length > 0) return "? super " + typeToJava(lower[0], mtvNames);
            Type[] upper = wt.getUpperBounds();
            if (upper.length > 0 && upper[0] != Object.class) return "? extends " + typeToJava(upper[0], mtvNames);
            return "?";
        }
        return "java.lang.Object";
    }

    private static boolean containsFreeTypeVar(Type t, Set<String> mtvNames) {
        if (t instanceof TypeVariable<?> tv) return !mtvNames.contains(tv.getName());
        if (t instanceof ParameterizedType pt) {
            for (Type a : pt.getActualTypeArguments()) {
                if (containsFreeTypeVar(a, mtvNames)) return true;
            }
        }
        if (t instanceof WildcardType wt) {
            for (Type b : wt.getUpperBounds()) if (containsFreeTypeVar(b, mtvNames)) return true;
            for (Type b : wt.getLowerBounds()) if (containsFreeTypeVar(b, mtvNames)) return true;
        }
        if (t instanceof GenericArrayType gat) return containsFreeTypeVar(gat.getGenericComponentType(), mtvNames);
        return false;
    }
}
