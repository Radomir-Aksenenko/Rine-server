package rine.paper.remap;

import org.objectweb.asm.ClassReader;
import org.objectweb.asm.ClassVisitor;
import org.objectweb.asm.ClassWriter;
import org.objectweb.asm.Handle;
import org.objectweb.asm.MethodVisitor;
import org.objectweb.asm.Opcodes;
import org.objectweb.asm.commons.ClassRemapper;
import org.objectweb.asm.commons.Remapper;

import java.util.Map;

/**
 * Single-pass ASM 9.9.1 bytecode remapper for legacy Spigot / CraftBukkit plugins.
 * Rewrites versioned {@code org.bukkit.craftbukkit.v1_XX_RX} and {@code net.minecraft.server.v1_XX_RX}
 * references, Paper Commodore {@code CLASS_TO_INTERFACE} / {@code Material} constants, and
 * reflective {@code Class.forName} / {@code getDeclaredField} / {@code getDeclaredMethod} calls.
 */
public final class LegacyPluginRemapper {
    private static final String REFLECT_OWNER = "rine/paper/remap/LegacyReflection";

    private static final Map<String, String> LEGACY_MATERIAL_FIELDS = Map.of(
        "CACTUS_GREEN", "GREEN_DYE",
        "DANDELION_YELLOW", "YELLOW_DYE",
        "ROSE_RED", "RED_DYE",
        "SIGN", "OAK_SIGN",
        "WALL_SIGN", "OAK_WALL_SIGN",
        "ZOMBIE_PIGMAN_SPAWN_EGG", "ZOMBIFIED_PIGLIN_SPAWN_EGG",
        "GRASS_PATH", "DIRT_PATH",
        "GRASS", "SHORT_GRASS",
        "SCUTE", "TURTLE_SCUTE",
        "CHAIN", "IRON_CHAIN"
    );

    private static final Remapper ASM_REMAPPER = new Remapper(Opcodes.ASM9) {
        @Override
        public String map(String internalName) {
            return LegacyMappings.mapInternalName(internalName);
        }

        @Override
        public String mapFieldName(String owner, String name, String descriptor) {
            String mappedOwner = map(owner);
            String mappedDesc = mapDesc(descriptor);
            return LegacyMappings.mapFieldName(mappedOwner, name, mappedDesc);
        }

        @Override
        public String mapMethodName(String owner, String name, String descriptor) {
            String mappedOwner = map(owner);
            String mappedDesc = mapMethodDesc(descriptor);
            return LegacyMappings.mapMethodName(mappedOwner, name, mappedDesc);
        }
    };

    private LegacyPluginRemapper() {}

    public static byte[] remapClassBytes(byte[] classBytes) {
        if (classBytes == null || classBytes.length < 8) return classBytes;
        ClassReader cr = new ClassReader(classBytes);
        ClassWriter cw = new ClassWriter(cr, 0);
        ClassVisitor cv = new ClassVisitor(Opcodes.ASM9, cw) {
            private boolean extendsInventoryView = false;

            @Override
            public void visit(int version, int access, String name, String signature, String superName, String[] interfaces) {
                if ("org/bukkit/inventory/InventoryView".equals(superName)) {
                    extendsInventoryView = true;
                    superName = "java/lang/Object";
                    String[] nextIfaces = new String[(interfaces == null ? 0 : interfaces.length) + 1];
                    if (interfaces != null) System.arraycopy(interfaces, 0, nextIfaces, 0, interfaces.length);
                    nextIfaces[nextIfaces.length - 1] = "org/bukkit/inventory/InventoryView";
                    interfaces = nextIfaces;
                }
                super.visit(version, access, name, signature, superName, interfaces);
            }

            @Override
            public MethodVisitor visitMethod(int access, String name, String descriptor, String signature, String[] exceptions) {
                MethodVisitor mv = super.visitMethod(access, name, descriptor, signature, exceptions);
                if (mv == null) return null;
                return new MethodVisitor(Opcodes.ASM9, mv) {
                    @Override
                    public void visitFieldInsn(int opcode, String owner, String fieldName, String desc) {
                        if ("org/bukkit/Material".equals(owner)) {
                            String renamed = LEGACY_MATERIAL_FIELDS.get(fieldName);
                            if (renamed != null) fieldName = renamed;
                        }
                        super.visitFieldInsn(opcode, owner, fieldName, desc);
                    }

                    @Override
                    public void visitMethodInsn(int opcode, String owner, String mName, String mDesc, boolean isInterface) {
                        if (extendsInventoryView && opcode == Opcodes.INVOKESPECIAL
                            && "org/bukkit/inventory/InventoryView".equals(owner) && "<init>".equals(mName)) {
                            super.visitMethodInsn(opcode, "java/lang/Object", mName, mDesc, false);
                            return;
                        }
                        if (LegacyMappings.isClassToInterface(owner) && opcode == Opcodes.INVOKEVIRTUAL) {
                            super.visitMethodInsn(Opcodes.INVOKEINTERFACE, owner, mName, mDesc, true);
                            return;
                        }
                        if (opcode == Opcodes.INVOKESTATIC && "java/lang/Class".equals(owner) && "forName".equals(mName)) {
                            if ("(Ljava/lang/String;)Ljava/lang/Class;".equals(mDesc)
                                || "(Ljava/lang/String;ZLjava/lang/ClassLoader;)Ljava/lang/Class;".equals(mDesc)) {
                                super.visitMethodInsn(Opcodes.INVOKESTATIC, REFLECT_OWNER, "forName", mDesc, false);
                                return;
                            }
                        }
                        if (opcode == Opcodes.INVOKEVIRTUAL && "java/lang/Class".equals(owner)) {
                            switch (mName) {
                                case "getDeclaredField" -> {
                                    if ("(Ljava/lang/String;)Ljava/lang/reflect/Field;".equals(mDesc)) {
                                        super.visitMethodInsn(Opcodes.INVOKESTATIC, REFLECT_OWNER, "getDeclaredField", "(Ljava/lang/Class;Ljava/lang/String;)Ljava/lang/reflect/Field;", false);
                                        return;
                                    }
                                }
                                case "getField" -> {
                                    if ("(Ljava/lang/String;)Ljava/lang/reflect/Field;".equals(mDesc)) {
                                        super.visitMethodInsn(Opcodes.INVOKESTATIC, REFLECT_OWNER, "getField", "(Ljava/lang/Class;Ljava/lang/String;)Ljava/lang/reflect/Field;", false);
                                        return;
                                    }
                                }
                                case "getDeclaredMethod" -> {
                                    if ("(Ljava/lang/String;[Ljava/lang/Class;)Ljava/lang/reflect/Method;".equals(mDesc)) {
                                        super.visitMethodInsn(Opcodes.INVOKESTATIC, REFLECT_OWNER, "getDeclaredMethod", "(Ljava/lang/Class;Ljava/lang/String;[Ljava/lang/Class;)Ljava/lang/reflect/Method;", false);
                                        return;
                                    }
                                }
                                case "getMethod" -> {
                                    if ("(Ljava/lang/String;[Ljava/lang/Class;)Ljava/lang/reflect/Method;".equals(mDesc)) {
                                        super.visitMethodInsn(Opcodes.INVOKESTATIC, REFLECT_OWNER, "getMethod", "(Ljava/lang/Class;Ljava/lang/String;[Ljava/lang/Class;)Ljava/lang/reflect/Method;", false);
                                        return;
                                    }
                                }
                            }
                        }
                        if (opcode == Opcodes.INVOKEVIRTUAL && "java/lang/ClassLoader".equals(owner)
                            && "loadClass".equals(mName) && "(Ljava/lang/String;)Ljava/lang/Class;".equals(mDesc)) {
                            super.visitMethodInsn(Opcodes.INVOKESTATIC, REFLECT_OWNER, "loadClass", "(Ljava/lang/ClassLoader;Ljava/lang/String;)Ljava/lang/Class;", false);
                            return;
                        }
                        super.visitMethodInsn(opcode, owner, mName, mDesc, isInterface);
                    }

                    @Override
                    public void visitInvokeDynamicInsn(String indyName, String indyDesc, Handle bsm, Object... bsmArgs) {
                        if (bsmArgs != null) {
                            for (int i = 0; i < bsmArgs.length; i++) {
                                if (bsmArgs[i] instanceof Handle h && h.getTag() == Opcodes.H_INVOKEVIRTUAL
                                    && LegacyMappings.isClassToInterface(h.getOwner())) {
                                    bsmArgs[i] = new Handle(Opcodes.H_INVOKEINTERFACE, h.getOwner(), h.getName(), h.getDesc(), true);
                                }
                            }
                        }
                        super.visitInvokeDynamicInsn(indyName, indyDesc, bsm, bsmArgs);
                    }

                    @Override
                    public void visitLdcInsn(Object value) {
                        if (value instanceof String s && (s.startsWith("org.bukkit.craftbukkit.v1_") || s.startsWith("net.minecraft.server.v1_"))) {
                            super.visitLdcInsn(LegacyMappings.mapDotName(s));
                            return;
                        }
                        super.visitLdcInsn(value);
                    }
                };
            }
        };
        cr.accept(new ClassRemapper(cv, ASM_REMAPPER), 0);
        return cw.toByteArray();
    }
}
