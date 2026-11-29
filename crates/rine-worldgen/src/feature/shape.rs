use super::state::Palette;

// Vanilla BlockState ids (tools/noise-golden/FeatureShapes.java).
const SHAPES: &[u8] = include_bytes!("../../assets/worldgen/feature_shapes.bin");
const OCCLUSION: &[u8] = include_bytes!("../../assets/worldgen/feature_occlusion.bin");
pub const DIRECTIONS: [(i32, i32, i32); 6] = [
    (0, -1, 0), (0, 1, 0), (0, 0, -1), (0, 0, 1), (-1, 0, 0), (1, 0, 0),
];

/// `Direction` by name, as the configs spell it.
pub fn direction_of(name: &str) -> Result<(i32, i32, i32), String> {
    Ok(match name {
        "up" => (0, 1, 0),
        "down" => (0, -1, 0),
        "north" => (0, 0, -1),
        "south" => (0, 0, 1),
        "west" => (-1, 0, 0),
        "east" => (1, 0, 0),
        other => return Err(format!("unknown direction {other}")),
    })
}

pub fn palette_shapes(palette: &Palette) -> Vec<[u8; 4]> {
    let blocks = &rine_data::init().blocks;
    palette.states().iter().map(|name| {
        blocks.parse_state(name).and_then(|state| {
            let i = state as usize * 3;
            let solid = u8::from(blocks.has(state, rine_data::blocks::flag::SOLID)) << 6;
            Some([*SHAPES.get(i)?, *SHAPES.get(i + 1)? | solid, *SHAPES.get(i + 2)?, *OCCLUSION.get(state as usize)?])
        }).unwrap_or_default()
    }).collect()
}
