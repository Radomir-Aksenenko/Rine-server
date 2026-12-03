//! Interned block states. Ids are indices into `names` (canonical `name[props]` strings from
//! `assets/worldgen/block_states.txt`, i.e. the default state of each block).

use std::collections::HashMap;

const STATES: &str = include_str!("../../assets/worldgen/block_states.txt");

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Blk(pub u16);

pub const AIR: Blk = Blk(0);

pub struct Interner {
    names: Vec<String>,
    fluid: Vec<bool>,
    index: HashMap<String, u16>,
    defaults: HashMap<String, String>,
}

impl Interner {
    pub fn new() -> Self {
        let mut defaults = HashMap::new();
        for line in STATES.lines().filter(|l| !l.starts_with('#')) {
            let mut parts = line.splitn(2, ' ');
            let id = parts.next().expect("block id").to_string();
            let state = parts.next().expect("block state").to_string();
            defaults.insert(id, state);
        }
        let mut interner = Interner {
            names: Vec::new(),
            fluid: Vec::new(),
            index: HashMap::new(),
            defaults,
        };
        // Id 0 is always air.
        let air = interner.get("minecraft:air");
        assert_eq!(air, AIR);
        interner
    }

    /// Interns the default state of block `id` (`minecraft:stone`, ...) or a canonical block state string.
    /// Falls back to `rine-data` for any vanilla block not in `block_states.txt` (custom datapack rules).
    pub fn get(&mut self, id: &str) -> Blk {
        let state = if let Some(s) = self.defaults.get(id) {
            s.clone()
        } else if id.contains('[') {
            id.to_string()
        } else {
            let norm = if id.contains(':') { id.to_string() } else { format!("minecraft:{id}") };
            if let Some(s) = self.defaults.get(&norm) {
                s.clone()
            } else {
                let b = &rine_data::init().blocks;
                let st = b.parse_state(&norm).unwrap_or_else(|| b.default_state(&norm));
                let formatted = b.format_state(st);
                self.defaults.insert(norm, formatted.clone());
                formatted
            }
        };
        if let Some(&i) = self.index.get(&state) {
            return Blk(i);
        }
        let i = self.names.len() as u16;
        let is_fluid = state.starts_with("minecraft:water") || state.starts_with("minecraft:lava");
        self.names.push(state.clone());
        self.fluid.push(is_fluid);
        self.index.insert(state, i);
        Blk(i)
    }

    /// Interns either a plain block id string (`"minecraft:stone"`) or a `BlockState` JSON object
    /// (`{"Name": "minecraft:oak_log", "Properties": {"axis": "x"}}`).
    pub fn get_json(&mut self, v: &serde_json::Value) -> Result<Blk, String> {
        if let Some(s) = v.as_str() {
            return Ok(self.get(s));
        }
        let name = v
            .get("Name")
            .or_else(|| v.get("name"))
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| format!("block state missing Name: {v}"))?;
        let Some(props) = v.get("Properties").or_else(|| v.get("properties")).and_then(serde_json::Value::as_object) else {
            return Ok(self.get(name));
        };
        if props.is_empty() {
            return Ok(self.get(name));
        }
        let b = &rine_data::init().blocks;
        let mut st = b.default_state(name);
        for (k, val) in props {
            if let Some(vs) = val.as_str() {
                if let Some(next) = b.with_prop(st, k, vs) {
                    st = next;
                }
            }
        }
        let formatted = b.format_state(st);
        Ok(self.get(&formatted))
    }

    pub fn name(&self, b: Blk) -> &str {
        &self.names[b.0 as usize]
    }

    /// `BlockState.isAir()` for the void and air states.
    pub fn is_air(&self, b: Blk) -> bool {
        b == AIR
    }

    /// `!state.getFluidState().isEmpty()`: water and lava carry a fluid.
    #[inline]
    pub fn is_fluid(&self, b: Blk) -> bool {
        self.fluid[b.0 as usize]
    }

    /// `BlockState.is(block)` by block id (the part before `[`).
    pub fn is_block(&self, b: Blk, id: &str) -> bool {
        let n = &self.names[b.0 as usize];
        match n.find('[') {
            Some(i) => &n[..i] == id,
            None => n == id,
        }
    }

    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// Default state string per plain block id (the `block_states.txt` table).
    pub fn defaults(&self) -> &HashMap<String, String> {
        &self.defaults
    }
}
