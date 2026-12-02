import java.io.ByteArrayOutputStream;
import java.io.DataOutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Comparator;
import java.util.HashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.zip.Deflater;
import java.util.zip.DeflaterOutputStream;
import java.util.zip.ZipEntry;
import java.util.zip.ZipFile;
import net.minecraft.SharedConstants;
import net.minecraft.core.BlockPos;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.nbt.CompoundTag;
import net.minecraft.nbt.NbtAccounter;
import net.minecraft.nbt.NbtIo;
import net.minecraft.nbt.NbtUtils;
import net.minecraft.server.Bootstrap;
import net.minecraft.world.level.EmptyBlockGetter;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.Mirror;
import net.minecraft.world.level.block.Rotation;
import net.minecraft.world.level.block.state.BlockState;
import net.minecraft.world.level.levelgen.structure.templatesystem.StructureTemplate;

/**
 * Bundles all vanilla 26.3 .nbt structure templates from server-26.3.jar into a compact
 * zlib-compressed binary table (RSTR v1), and dumps exact BlockState rotate/mirror LUTs
 * for every vanilla block state (RSTX v1).
 *
 * Usage: java -cp <jars> BundleStructures.java <server-jar> <out-templates.bin.z> <out-transforms.bin.z>
 */
public class BundleStructures {
    private static final class StringTable {
        final Map<String, Integer> index = new LinkedHashMap<>();
        final List<String> list = new ArrayList<>();

        int intern(String s) {
            Integer id = index.get(s);
            if (id != null) return id;
            int next = list.size();
            index.put(s, next);
            list.add(s);
            return next;
        }
    }

    private static final class NbtTable {
        final Map<ByteKey, Integer> index = new HashMap<>();
        final List<byte[]> list = new ArrayList<>();

        int intern(CompoundTag tag) throws Exception {
            ByteArrayOutputStream baos = new ByteArrayOutputStream();
            DataOutputStream dos = new DataOutputStream(baos);
            NbtIo.write(tag, dos);
            dos.flush();
            byte[] bytes = baos.toByteArray();
            ByteKey key = new ByteKey(bytes);
            Integer id = index.get(key);
            if (id != null) return id;
            int next = list.size();
            index.put(key, next);
            list.add(bytes);
            return next;
        }
    }

    private record ByteKey(byte[] data) {
        @Override
        public int hashCode() {
            return java.util.Arrays.hashCode(data);
        }

        @Override
        public boolean equals(Object o) {
            return o instanceof ByteKey other && java.util.Arrays.equals(data, other.data);
        }
    }

    private record RawBlock(int x, int y, int z, int stateIdx, int nbtIdx) {}
    private record RawEntity(double px, double py, double pz, int bx, int by, int bz, int nbtIdx) {}
    private record RawTemplate(String id, int sx, int sy, int sz, List<List<RawBlock>> palettes, List<RawEntity> entities) {}

    public static void main(String[] args) throws Exception {
        if (args.length < 3) {
            throw new IllegalArgumentException("Usage: BundleStructures <server-jar> <out-templates.bin.z> <out-transforms.bin.z>");
        }
        SharedConstants.tryDetectVersion();
        Bootstrap.bootStrap();

        Path jarPath = Path.of(args[0]);
        Path outTemplates = Path.of(args[1]);
        Path outTransforms = Path.of(args[2]);

        writeStateTransforms(outTransforms);
        writeTemplates(jarPath, outTemplates);
    }

    private static void writeStateTransforms(Path outPath) throws Exception {
        int count = Block.BLOCK_STATE_REGISTRY.size();
        ByteArrayOutputStream raw = new ByteArrayOutputStream(count * 12);
        DataOutputStream dos = new DataOutputStream(raw);
        dos.writeBytes("RSTX");
        dos.writeInt(1); // version
        dos.writeInt(count);
        Rotation[] rots = {Rotation.CLOCKWISE_90, Rotation.CLOCKWISE_180, Rotation.COUNTERCLOCKWISE_90};
        Mirror[] mirrors = {Mirror.LEFT_RIGHT, Mirror.FRONT_BACK};
        int changed = 0;
        for (int id = 0; id < count; id++) {
            BlockState state = Block.BLOCK_STATE_REGISTRY.byId(id);
            int[] out = new int[5];
            boolean diff = false;
            for (int r = 0; r < 3; r++) {
                int rid = Block.BLOCK_STATE_REGISTRY.getId(state.rotate(rots[r]));
                out[r] = rid;
                if (rid != id) diff = true;
            }
            for (int m = 0; m < 2; m++) {
                int mid = Block.BLOCK_STATE_REGISTRY.getId(state.mirror(mirrors[m]));
                out[3 + m] = mid;
                if (mid != id) diff = true;
            }
            if (diff) {
                changed++;
            }
            // Write delta-encoded u16s (actually raw i32/u16 values; state count < 65535)
            for (int v : out) {
                dos.writeShort(v);
            }
        }
        dos.flush();
        writeZlib(outPath, raw.toByteArray());
        System.out.printf("Wrote state transforms: %d states (%d transformable), %d bytes compressed%n",
                count, changed, Files.size(outPath));
    }

    private static void writeTemplates(Path jarPath, Path outPath) throws Exception {
        StringTable states = new StringTable();
        NbtTable nbts = new NbtTable();
        List<RawTemplate> templates = new ArrayList<>();

        try (ZipFile zip = new ZipFile(jarPath.toFile())) {
            List<? extends ZipEntry> entries = zip.stream()
                    .filter(e -> !e.isDirectory() && e.getName().startsWith("data/minecraft/structure/") && e.getName().endsWith(".nbt"))
                    .sorted(Comparator.comparing(ZipEntry::getName))
                    .toList();

            var palettesField = StructureTemplate.class.getDeclaredField("palettes");
            palettesField.setAccessible(true);
            var entitiesField = StructureTemplate.class.getDeclaredField("entityInfoList");
            entitiesField.setAccessible(true);

            for (ZipEntry entry : entries) {
                String rel = entry.getName().substring("data/minecraft/structure/".length());
                String id = "minecraft:" + rel.substring(0, rel.length() - 4);
                CompoundTag tag;
                try (var is = zip.getInputStream(entry)) {
                    tag = NbtIo.readCompressed(is, NbtAccounter.unlimitedHeap());
                }
                StructureTemplate tpl = new StructureTemplate();
                tpl.load(BuiltInRegistries.BLOCK, tag);
                var sz = tpl.getSize();
                @SuppressWarnings("unchecked")
                List<StructureTemplate.Palette> tplPalettes = (List<StructureTemplate.Palette>) palettesField.get(tpl);
                @SuppressWarnings("unchecked")
                List<StructureTemplate.StructureEntityInfo> tplEntities = (List<StructureTemplate.StructureEntityInfo>) entitiesField.get(tpl);
                List<List<RawBlock>> palettes = new ArrayList<>(tplPalettes.size());
                for (StructureTemplate.Palette pal : tplPalettes) {
                    List<RawBlock> blocks = new ArrayList<>(pal.blocks().size());
                    for (StructureTemplate.StructureBlockInfo info : pal.blocks()) {
                        int stIdx = states.intern(stateName(info.state()));
                        int nbtIdx = info.nbt() != null ? nbts.intern(info.nbt()) : -1;
                        blocks.add(new RawBlock(info.pos().getX(), info.pos().getY(), info.pos().getZ(), stIdx, nbtIdx));
                    }
                    palettes.add(blocks);
                }
                List<RawEntity> entities = new ArrayList<>(tplEntities.size());
                for (StructureTemplate.StructureEntityInfo e : tplEntities) {
                    int nbtIdx = e.nbt != null ? nbts.intern(e.nbt) : -1;
                    entities.add(new RawEntity(e.pos.x, e.pos.y, e.pos.z, e.blockPos.getX(), e.blockPos.getY(), e.blockPos.getZ(), nbtIdx));
                }
                templates.add(new RawTemplate(id, sz.getX(), sz.getY(), sz.getZ(), palettes, entities));
            }
        }

        ByteArrayOutputStream raw = new ByteArrayOutputStream(16 * 1024 * 1024);
        DataOutputStream dos = new DataOutputStream(raw);
        dos.writeBytes("RSTR");
        dos.writeInt(1); // version

        dos.writeInt(states.list.size());
        for (String s : states.list) {
            writeStr(dos, s);
        }

        dos.writeInt(nbts.list.size());
        for (byte[] b : nbts.list) {
            dos.writeInt(b.length);
            dos.write(b);
        }

        dos.writeInt(templates.size());
        for (RawTemplate t : templates) {
            writeStr(dos, t.id);
            dos.writeInt(t.sx);
            dos.writeInt(t.sy);
            dos.writeInt(t.sz);
            dos.writeByte(t.palettes.size());
            for (List<RawBlock> pal : t.palettes) {
                dos.writeInt(pal.size());
                for (RawBlock b : pal) {
                    dos.writeShort(b.x);
                    dos.writeShort(b.y);
                    dos.writeShort(b.z);
                    dos.writeShort(b.stateIdx);
                    dos.writeInt(b.nbtIdx);
                }
            }
            dos.writeShort(t.entities.size());
            for (RawEntity e : t.entities) {
                dos.writeDouble(e.px);
                dos.writeDouble(e.py);
                dos.writeDouble(e.pz);
                dos.writeShort(e.bx);
                dos.writeShort(e.by);
                dos.writeShort(e.bz);
                dos.writeInt(e.nbtIdx);
            }
        }
        dos.flush();
        writeZlib(outPath, raw.toByteArray());
        System.out.printf("Wrote %d templates (%d unique states, %d unique NBTs), raw=%d bytes, compressed=%d bytes%n",
                templates.size(), states.list.size(), nbts.list.size(), raw.size(), Files.size(outPath));
    }

    private static void writeStr(DataOutputStream dos, String s) throws Exception {
        byte[] b = s.getBytes(StandardCharsets.UTF_8);
        dos.writeShort(b.length);
        dos.write(b);
    }

    private static void writeZlib(Path outPath, byte[] data) throws Exception {
        Files.createDirectories(outPath.getParent());
        ByteArrayOutputStream compressed = new ByteArrayOutputStream(data.length / 4);
        Deflater deflater = new Deflater(Deflater.BEST_COMPRESSION);
        try (DeflaterOutputStream zos = new DeflaterOutputStream(compressed, deflater)) {
            zos.write(data);
        } finally {
            deflater.end();
        }
        Files.write(outPath, compressed.toByteArray());
    }

    private static String stateName(BlockState state) {
        String name = BuiltInRegistries.BLOCK.getKey(state.getBlock()).toString();
        var properties = NbtUtils.writeBlockState(state).getCompoundOrEmpty("properties");
        var keys = properties.keySet().stream().sorted().toList();
        if (keys.isEmpty()) return name;
        return name + "[" + String.join(",", keys.stream().map(k -> k + "=" + properties.getStringOr(k, "")).toList()) + "]";
    }
}
