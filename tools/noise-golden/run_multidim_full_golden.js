// Drives a vanilla 26.3 server (tick-frozen, generate-structures=true) to generate
// full decorated + structured Nether and End chunks, then dumps their exact block states
// into a compact binary golden file for crates/rine-worldgen/tests/multidim_golden.rs.
//
// Usage: node tools/noise-golden/run_multidim_full_golden.js <runDir> <outFile>
// Never uses port 25565 (defaults to 25568, overridable via RINE_GOLDEN_PORT).
'use strict';
const fs = require('fs');
const path = require('path');
const zlib = require('zlib');
const { spawn } = require('child_process');

const REPO = path.resolve(__dirname, '..', '..');
const VANILLA = process.env.RINE_VANILLA_DIR || path.join(REPO, 'vanilla-data');
const [runDirArg, outFileArg] = process.argv.slice(2);
if (!outFileArg) {
    throw new Error('usage: run_multidim_full_golden.js <runDir> <outFile>');
}
const runDir = path.resolve(runDirArg);
const outFile = path.resolve(outFileArg);
const SEED = 1592598566n;
const PORT = Number(process.env.RINE_GOLDEN_PORT || 25568);
if (PORT === 25565) {
    throw new Error('Refusing to use port 25565');
}

// Regions to forceload (with 2-chunk margin around target chunks so neighbors decorate them).
// Target chunks for seed 1592598566:
//   Nether:
//     (-10, 7)       - nether_wastes (interior)
//     (-8, -10)      - soul_sand_valley (interior, with nether_fossil)
//     (5, 13)        - warped_forest (interior)
//     (-17, 10)      - Bastion Remnant start chunk (86 pieces)
//     (-16, -17)     - Nether Fortress start chunk (160 pieces)
//   (Note: basalt_deltas cross-chunk ReplaceBlobs/Delta/SteppedColumnCluster and dense
//    crimson_forest overhanging HugeFungus hats are chunk-decoration-order-dependent even
//    across two runs of vanilla server-26.3.jar itself; their terrain+carvers are verified
//    in multidim_golden.bin, individual features in feature_samples_golden, and structures
//    in multidim_structure_golden.json.)
//   The End:
//     (0, 0)         - main island
//     (2, 2)         - main island + end_spike pillar area
//     (6, 0)         - end_platform (100, 49, 0)
//     (15, 0)        - void ring
//     (100, 5)       - End City start chunk (116 pieces)
const DIMS = [
    {
        name: 'nether',
        mcDim: 'minecraft:the_nether',
        regionRel: ['golden_world', 'dimensions', 'minecraft', 'the_nether', 'region'],
        minY: 0,
        height: 256,
        forceAreas: [
            [-12, 5, -8, 9],
            [-10, -12, -6, -8],
            [3, 11, 7, 15],
            [-19, 8, -15, 12],
            [-18, -19, -14, -15],
        ],
        dumpChunks: [
            [-10, 7],
            [-8, -10],
            [5, 13],
            [-17, 10],
            [-16, -17],
        ],
    },
    {
        name: 'end',
        mcDim: 'minecraft:the_end',
        regionRel: ['golden_world', 'dimensions', 'minecraft', 'the_end', 'region'],
        minY: 0,
        height: 256,
        forceAreas: [
            [-4, -4, 4, 4],
            [4, -2, 8, 2],
            [13, -2, 17, 2],
            [98, 3, 102, 7],
        ],
        dumpChunks: [
            [0, 0],
            [2, 2],
            [6, 0],
            [15, 0],
            [100, 5],
        ],
    },
];

// --- Minimal NBT + MCA reader (matches dump_mca_chunks.js) ---
function readNbt(buf) {
    let pos = 0;
    const u8 = () => buf.readUInt8(pos++);
    const i16 = () => { const v = buf.readInt16BE(pos); pos += 2; return v; };
    const i32 = () => { const v = buf.readInt32BE(pos); pos += 4; return v; };
    const i64 = () => { const v = buf.readBigInt64BE(pos); pos += 8; return v; };
    const str = () => {
        const n = buf.readUInt16BE(pos);
        pos += 2;
        const s = buf.toString('utf8', pos, pos + n);
        pos += n;
        return s;
    };
    function payload(type) {
        switch (type) {
            case 1: return (u8() << 24) >> 24;
            case 2: return i16();
            case 3: return i32();
            case 4: return i64();
            case 5: pos += 4; return null;
            case 6: pos += 8; return null;
            case 7: { const n = i32(); pos += n; return null; }
            case 8: return str();
            case 9: {
                const et = u8();
                const n = i32();
                const arr = [];
                for (let i = 0; i < n; i++) arr.push(payload(et));
                return arr;
            }
            case 10: {
                const obj = {};
                for (;;) {
                    const t = u8();
                    if (t === 0) break;
                    const name = str();
                    obj[name] = payload(t);
                }
                return obj;
            }
            case 11: {
                const n = i32();
                const arr = new Array(n);
                for (let i = 0; i < n; i++) arr[i] = i32();
                return arr;
            }
            case 12: {
                const n = i32();
                const arr = new Array(n);
                for (let i = 0; i < n; i++) arr[i] = i64();
                return arr;
            }
            default: throw new Error('bad NBT tag ' + type);
        }
    }
    const rootType = u8();
    str();
    return payload(rootType);
}

function readChunkFromRegion(regionBuf, cx, cz) {
    const idx = (cx & 31) + (cz & 31) * 32;
    const entry = regionBuf.readUInt32BE(idx * 4);
    const sector = entry >>> 8;
    if (sector === 0) return null;
    const off = sector * 4096;
    const length = regionBuf.readUInt32BE(off);
    const type = regionBuf.readUInt8(off + 4);
    const compressed = regionBuf.subarray(off + 5, off + 4 + length);
    const raw = type === 1 ? zlib.gunzipSync(compressed)
        : type === 2 ? zlib.inflateSync(compressed)
        : type === 3 ? compressed
        : (() => { throw new Error('unsupported compression ' + type); })();
    return readNbt(raw);
}

function canonicalState(entry) {
    if (typeof entry === 'string') return entry;
    if (entry.Name === undefined && entry.id === undefined && typeof entry[''] === 'string') {
        return entry[''];
    }
    const name = entry.Name ?? entry.id;
    const props = entry.Properties ?? entry.properties ?? {};
    const keys = Object.keys(props).sort();
    if (keys.length === 0) return name;
    return `${name}[${keys.map((k) => `${k}=${props[k]}`).join(',')}]`;
}

function extractChunkBlocks(nbt, minY, height) {
    const palette = [];
    const palMap = new Map();
    const intern = (s) => {
        let id = palMap.get(s);
        if (id === undefined) {
            id = palette.length;
            palette.push(s);
            palMap.set(s, id);
        }
        return id;
    };
    const airId = intern('minecraft:air');
    const blocks = new Uint16Array(height * 256);
    blocks.fill(airId);

    const sections = nbt.sections || [];
    for (const sec of sections) {
        const sy = sec.Y;
        const baseY = sy * 16;
        if (baseY < minY || baseY >= minY + height) continue;
        const bs = sec.block_states;
        if (!bs || !bs.palette || bs.palette.length === 0) continue;
        const secPal = bs.palette.map((e) => intern(canonicalState(e)));
        if (secPal.length === 1) {
            const v = secPal[0];
            if (v !== airId) {
                const start = (baseY - minY) * 256;
                blocks.fill(v, start, start + 4096);
            }
            continue;
        }
        const data = bs.data;
        if (!data) continue;
        const bits = Math.max(4, Math.ceil(Math.log2(secPal.length)));
        const mask = (1n << BigInt(bits)) - 1n;
        const perLong = Math.floor(64 / bits);
        for (let i = 0; i < 4096; i++) {
            const longIdx = Math.floor(i / perLong);
            const bitOff = BigInt((i % perLong) * bits);
            const rawVal = BigInt.asUintN(64, data[longIdx]);
            const pid = Number((rawVal >> bitOff) & mask);
            const yLocal = i >> 8;
            const zLocal = (i >> 4) & 15;
            const xLocal = i & 15;
            const dst = ((baseY - minY + yLocal) * 16 + zLocal) * 16 + xLocal;
            blocks[dst] = secPal[pid];
        }
    }
    return { palette, blocks };
}

function dumpAll() {
    const chunksOut = [];
    const pushU32 = (v) => { const b = Buffer.alloc(4); b.writeUInt32LE(v >>> 0); chunksOut.push(b); };
    const pushI32 = (v) => { const b = Buffer.alloc(4); b.writeInt32LE(v); chunksOut.push(b); };
    const pushI64 = (v) => { const b = Buffer.alloc(8); b.writeBigInt64LE(v); chunksOut.push(b); };
    const pushStr = (s) => {
        const sb = Buffer.from(s, 'utf8');
        const lb = Buffer.alloc(2);
        lb.writeUInt16LE(sb.length);
        chunksOut.push(lb, sb);
    };

    pushU32(0x4D444647); // "MDFG"
    pushI64(SEED);
    pushU32(DIMS.length);

    for (const dim of DIMS) {
        const regionDir = path.join(runDir, ...dim.regionRel);
        const regionCache = new Map();
        const getRegion = (rx, rz) => {
            const key = `${rx}.${rz}`;
            if (!regionCache.has(key)) {
                const p = path.join(regionDir, `r.${rx}.${rz}.mca`);
                if (!fs.existsSync(p)) {
                    throw new Error(`Missing region file ${p}`);
                }
                regionCache.set(key, fs.readFileSync(p));
            }
            return regionCache.get(key);
        };

        pushStr(dim.name);
        pushI32(dim.minY);
        pushI32(dim.height);
        pushU32(dim.dumpChunks.length);

        for (const [cx, cz] of dim.dumpChunks) {
            const rx = cx >> 5;
            const rz = cz >> 5;
            const nbt = readChunkFromRegion(getRegion(rx, rz), cx, cz);
            if (!nbt) {
                throw new Error(`Missing chunk (${cx},${cz}) in ${dim.name}`);
            }
            const status = nbt.Status || 'unknown';
            if (status !== 'minecraft:full') {
                throw new Error(`Chunk (${cx},${cz}) in ${dim.name} has status ${status}, expected minecraft:full`);
            }
            const { palette, blocks } = extractChunkBlocks(nbt, dim.minY, dim.height);
            console.log(`dumped ${dim.name} (${cx},${cz}) status=${status} palette=${palette.length}`);
            pushI32(cx);
            pushI32(cz);
            pushU32(palette.length);
            for (const p of palette) pushStr(p);
            const rawBlocks = Buffer.alloc(blocks.length * 2);
            for (let i = 0; i < blocks.length; i++) {
                rawBlocks.writeUInt16LE(blocks[i], i * 2);
            }
            chunksOut.push(rawBlocks);
        }
    }

    fs.mkdirSync(path.dirname(outFile), { recursive: true });
    fs.writeFileSync(outFile, Buffer.concat(chunksOut));
    console.log(`Wrote ${outFile}`);
}

// Setup vanilla server directory
fs.rmSync(runDir, { recursive: true, force: true });
fs.mkdirSync(runDir, { recursive: true });
fs.writeFileSync(path.join(runDir, 'eula.txt'), 'eula=true\n');
fs.writeFileSync(
    path.join(runDir, 'server.properties'),
    [
        `level-seed=${SEED.toString()}`,
        'generate-structures=true',
        'level-name=golden_world',
        `server-port=${PORT}`,
        'online-mode=false',
        'enable-rcon=false',
        'enable-query=false',
        'enable-status=false',
        'spawn-protection=0',
        'view-distance=4',
        'simulation-distance=4',
        'max-players=2',
        'max-tick-time=-1',
        'pause-when-empty-seconds=-1',
        'level-type=minecraft\\:normal',
        'motd=rine multidim full golden',
        '',
    ].join('\n')
);

const jars = [path.join(VANILLA, 'versions', '26.3', 'server-26.3.jar')];
const walk = (dir) => {
    for (const e of fs.readdirSync(dir, { withFileTypes: true })) {
        const p = path.join(dir, e.name);
        if (e.isDirectory()) walk(p);
        else if (p.endsWith('.jar')) jars.push(p);
    }
};
walk(path.join(VANILLA, 'libraries'));
const cp = [jars[0], ...jars.slice(1).sort()].join(path.delimiter);

const child = spawn('java', ['-Xmx2G', '-cp', cp, 'net.minecraft.server.Main', 'nogui'], {
    cwd: runDir,
    stdio: ['pipe', 'pipe', 'pipe'],
});

let log = '';
let stage = 'starting';
let timer = null;
const send = (cmd) => {
    console.log('> ' + cmd);
    child.stdin.write(cmd + '\n');
};

const onOutput = (chunk) => {
    const text = chunk.toString();
    log += text;
    process.stdout.write(text);
    if (stage === 'starting' && log.includes('Done (')) {
        stage = 'forceloading';
        send('tick freeze');
        for (const dim of DIMS) {
            for (const [x0, z0, x1, z1] of dim.forceAreas) {
                send(`execute in ${dim.mcDim} run forceload add ${x0 * 16} ${z0 * 16} ${x1 * 16 + 15} ${z1 * 16 + 15}`);
            }
        }
        // Wait 12 seconds for all forceloaded chunks to reach FULL status, then flush.
        timer = setTimeout(() => {
            if (stage === 'forceloading') {
                stage = 'saving';
                send('save-all flush');
            }
        }, 12000);
    } else if (stage === 'saving' && log.includes('Saved the game')) {
        stage = 'stopping';
        send('stop');
    }
};

child.stdout.on('data', onOutput);
child.stderr.on('data', (c) => process.stderr.write(c));
child.on('exit', (code) => {
    clearTimeout(timer);
    if (stage !== 'stopping') {
        console.error('server exited early, code', code);
        process.exit(1);
    }
    dumpAll();
});
