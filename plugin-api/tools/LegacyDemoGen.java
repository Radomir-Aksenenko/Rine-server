import org.objectweb.asm.ClassWriter;
import org.objectweb.asm.Label;
import org.objectweb.asm.MethodVisitor;
import org.objectweb.asm.Opcodes;
import org.objectweb.asm.Type;

import java.io.FileOutputStream;
import java.nio.charset.StandardCharsets;
import java.util.jar.JarEntry;
import java.util.jar.JarOutputStream;

/**
 * Generates {@code plugin-api/examples/legacy-nms-demo.jar} containing authentic pre-26.3
 * versioned CraftBukkit ({@code v1_20_R3}), Spigot NMS ({@code v1_16_R3}), {@code Material.GRASS},
 * {@code INVOKEVIRTUAL InventoryView}, and {@code Class.forName}/{@code getDeclaredField} bytecode.
 */
public final class LegacyDemoGen {
    public static void main(String[] args) throws Exception {
        String outJar = args[0];
        byte[] classBytes = buildPluginClass();
        String pluginYml = "name: LegacyNmsDemo\n"
            + "version: 1.0.0\n"
            + "main: legacydemo.LegacyNmsPlugin\n"
            + "api-version: '1.16'\n"
            + "commands:\n"
            + "  legacynms:\n"
            + "    description: Legacy NMS remapper test\n";

        try (JarOutputStream jos = new JarOutputStream(new FileOutputStream(outJar))) {
            jos.putNextEntry(new JarEntry("plugin.yml"));
            jos.write(pluginYml.getBytes(StandardCharsets.UTF_8));
            jos.closeEntry();

            jos.putNextEntry(new JarEntry("legacydemo/LegacyNmsPlugin.class"));
            jos.write(classBytes);
            jos.closeEntry();
        }
    }

    private static byte[] buildPluginClass() {
        ClassWriter cw = new ClassWriter(ClassWriter.COMPUTE_FRAMES | ClassWriter.COMPUTE_MAXS);
        cw.visit(Opcodes.V17, Opcodes.ACC_PUBLIC | Opcodes.ACC_FINAL,
            "legacydemo/LegacyNmsPlugin", null, "org/bukkit/plugin/java/JavaPlugin", null);

        MethodVisitor init = cw.visitMethod(Opcodes.ACC_PUBLIC, "<init>", "()V", null, null);
        init.visitCode();
        init.visitVarInsn(Opcodes.ALOAD, 0);
        init.visitMethodInsn(Opcodes.INVOKESPECIAL, "org/bukkit/plugin/java/JavaPlugin", "<init>", "()V", false);
        init.visitInsn(Opcodes.RETURN);
        init.visitMaxs(0, 0);
        init.visitEnd();

        MethodVisitor onEnable = cw.visitMethod(Opcodes.ACC_PUBLIC, "onEnable", "()V", null, null);
        onEnable.visitCode();
        onEnable.visitInsn(Opcodes.RETURN);
        onEnable.visitMaxs(0, 0);
        onEnable.visitEnd();

        MethodVisitor onCmd = cw.visitMethod(
            Opcodes.ACC_PUBLIC,
            "onCommand",
            "(Lorg/bukkit/command/CommandSender;Lorg/bukkit/command/Command;Ljava/lang/String;[Ljava/lang/String;)Z",
            null,
            null
        );
        onCmd.visitCode();
        Label notPlayer = new Label();
        onCmd.visitVarInsn(Opcodes.ALOAD, 1);
        onCmd.visitTypeInsn(Opcodes.INSTANCEOF, "org/bukkit/entity/Player");
        onCmd.visitJumpInsn(Opcodes.IFEQ, notPlayer);

        onCmd.visitVarInsn(Opcodes.ALOAD, 1);
        onCmd.visitTypeInsn(Opcodes.CHECKCAST, "org/bukkit/entity/Player");
        onCmd.visitVarInsn(Opcodes.ASTORE, 5);

        // 1. Versioned CraftServer.getServer()
        onCmd.visitMethodInsn(Opcodes.INVOKESTATIC, "org/bukkit/Bukkit", "getServer", "()Lorg/bukkit/Server;", false);
        onCmd.visitTypeInsn(Opcodes.CHECKCAST, "org/bukkit/craftbukkit/v1_20_R3/CraftServer");
        onCmd.visitMethodInsn(Opcodes.INVOKEVIRTUAL, "org/bukkit/craftbukkit/v1_20_R3/CraftServer", "getServer",
            "()Lnet/minecraft/server/v1_16_R3/DedicatedServer;", false);
        onCmd.visitInsn(Opcodes.POP);

        // 2. Versioned CraftPlayer.getHandle().playerConnection.networkManager
        onCmd.visitVarInsn(Opcodes.ALOAD, 5);
        onCmd.visitTypeInsn(Opcodes.CHECKCAST, "org/bukkit/craftbukkit/v1_20_R3/entity/CraftPlayer");
        onCmd.visitMethodInsn(Opcodes.INVOKEVIRTUAL, "org/bukkit/craftbukkit/v1_20_R3/entity/CraftPlayer", "getHandle",
            "()Lnet/minecraft/server/v1_16_R3/EntityPlayer;", false);
        onCmd.visitFieldInsn(Opcodes.GETFIELD, "net/minecraft/server/v1_16_R3/EntityPlayer", "playerConnection",
            "Lnet/minecraft/server/v1_16_R3/PlayerConnection;");
        onCmd.visitFieldInsn(Opcodes.GETFIELD, "net/minecraft/server/v1_16_R3/PlayerConnection", "networkManager",
            "Lnet/minecraft/server/v1_16_R3/NetworkManager;");
        onCmd.visitInsn(Opcodes.POP);

        // 3. NBTTagCompound.setString
        onCmd.visitTypeInsn(Opcodes.NEW, "net/minecraft/server/v1_16_R3/NBTTagCompound");
        onCmd.visitInsn(Opcodes.DUP);
        onCmd.visitMethodInsn(Opcodes.INVOKESPECIAL, "net/minecraft/server/v1_16_R3/NBTTagCompound", "<init>", "()V", false);
        onCmd.visitVarInsn(Opcodes.ASTORE, 6);
        onCmd.visitVarInsn(Opcodes.ALOAD, 6);
        onCmd.visitLdcInsn("k");
        onCmd.visitLdcInsn("v");
        onCmd.visitMethodInsn(Opcodes.INVOKEVIRTUAL, "net/minecraft/server/v1_16_R3/NBTTagCompound", "setString",
            "(Ljava/lang/String;Ljava/lang/String;)V", false);

        // 4. Legacy Material.GRASS
        onCmd.visitFieldInsn(Opcodes.GETSTATIC, "org/bukkit/Material", "GRASS", "Lorg/bukkit/Material;");
        onCmd.visitVarInsn(Opcodes.ASTORE, 7);

        // 5. Commodore INVOKEVIRTUAL InventoryView.getTopInventory()
        onCmd.visitVarInsn(Opcodes.ALOAD, 5);
        onCmd.visitMethodInsn(Opcodes.INVOKEINTERFACE, "org/bukkit/entity/Player", "getOpenInventory",
            "()Lorg/bukkit/inventory/InventoryView;", true);
        onCmd.visitMethodInsn(Opcodes.INVOKEVIRTUAL, "org/bukkit/inventory/InventoryView", "getTopInventory",
            "()Lorg/bukkit/inventory/Inventory;", false);
        onCmd.visitInsn(Opcodes.POP);

        // 6. Class.forName("org.bukkit.craftbukkit.v1_20_R3.CraftWorld")
        onCmd.visitLdcInsn("org.bukkit.craftbukkit.v1_20_R3.CraftWorld");
        onCmd.visitMethodInsn(Opcodes.INVOKESTATIC, "java/lang/Class", "forName",
            "(Ljava/lang/String;)Ljava/lang/Class;", false);
        onCmd.visitInsn(Opcodes.POP);

        // 7. EntityPlayer.class.getDeclaredField("playerConnection")
        onCmd.visitLdcInsn(Type.getObjectType("net/minecraft/server/v1_16_R3/EntityPlayer"));
        onCmd.visitLdcInsn("playerConnection");
        onCmd.visitMethodInsn(Opcodes.INVOKEVIRTUAL, "java/lang/Class", "getDeclaredField",
            "(Ljava/lang/String;)Ljava/lang/reflect/Field;", false);
        onCmd.visitInsn(Opcodes.POP);

        // 8. Send confirmation message
        onCmd.visitVarInsn(Opcodes.ALOAD, 5);
        onCmd.visitLdcInsn("LEGACY_NMS_OK");
        onCmd.visitMethodInsn(Opcodes.INVOKEINTERFACE, "org/bukkit/entity/Player", "sendMessage",
            "(Ljava/lang/String;)V", true);

        onCmd.visitLabel(notPlayer);
        onCmd.visitInsn(Opcodes.ICONST_1);
        onCmd.visitInsn(Opcodes.IRETURN);
        onCmd.visitMaxs(0, 0);
        onCmd.visitEnd();

        cw.visitEnd();
        return cw.toByteArray();
    }
}
