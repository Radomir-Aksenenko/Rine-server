//! Vanilla 26.3 dimension metadata and identifiers (`minecraft:overworld`,
//! `minecraft:the_nether`, `minecraft:the_end`).
//! Values match `vanilla-data/generated/data/minecraft/dimension_type/*.json`.

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum DimensionId {
    #[default]
    Overworld = 0,
    Nether = 1,
    End = 2,
}

impl DimensionId {
    pub const COUNT: usize = 3;
    pub const ALL: [DimensionId; 3] = [Self::Overworld, Self::Nether, Self::End];

    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    #[inline]
    pub const fn from_index(i: usize) -> Option<Self> {
        match i {
            0 => Some(Self::Overworld),
            1 => Some(Self::Nether),
            2 => Some(Self::End),
            _ => None,
        }
    }

    /// Resource location key (`minecraft:overworld`, `minecraft:the_nether`, `minecraft:the_end`).
    #[inline]
    pub const fn key(self) -> &'static str {
        match self {
            Self::Overworld => "minecraft:overworld",
            Self::Nether => "minecraft:the_nether",
            Self::End => "minecraft:the_end",
        }
    }

    /// Short path segment without namespace.
    #[inline]
    pub const fn short_name(self) -> &'static str {
        match self {
            Self::Overworld => "overworld",
            Self::Nether => "the_nether",
            Self::End => "the_end",
        }
    }

    /// Parses either `"minecraft:the_nether"` or `"the_nether"` (and overworld / the_end).
    pub fn from_key(s: &str) -> Option<Self> {
        let bare = s.strip_prefix("minecraft:").unwrap_or(s);
        match bare {
            "overworld" => Some(Self::Overworld),
            "the_nether" => Some(Self::Nether),
            "the_end" => Some(Self::End),
            _ => None,
        }
    }

    /// Dimension type registry key (matches `minecraft:dimension_type`).
    #[inline]
    pub const fn dim_type_key(self) -> &'static str {
        self.key()
    }

    /// Default world clock key (`minecraft:world_clock`), if any.
    #[inline]
    pub const fn default_clock_key(self) -> Option<&'static str> {
        match self {
            Self::Overworld => Some("minecraft:overworld"),
            Self::Nether => None,
            Self::End => Some("minecraft:the_end"),
        }
    }

    #[inline]
    pub const fn min_y(self) -> i32 {
        match self {
            Self::Overworld => -64,
            Self::Nether | Self::End => 0,
        }
    }

    #[inline]
    pub const fn height(self) -> i32 {
        match self {
            Self::Overworld => 384,
            Self::Nether | Self::End => 256,
        }
    }

    #[inline]
    pub const fn max_y(self) -> i32 {
        self.min_y() + self.height() - 1
    }

    #[inline]
    pub const fn logical_height(self) -> i32 {
        match self {
            Self::Overworld => 384,
            Self::Nether => 128,
            Self::End => 256,
        }
    }

    #[inline]
    pub const fn sections(self) -> usize {
        (self.height() / 16) as usize
    }

    #[inline]
    pub const fn min_section_y(self) -> i32 {
        self.min_y() >> 4
    }

    #[inline]
    pub const fn sea_level(self) -> i32 {
        match self {
            Self::Overworld => 63,
            Self::Nether => 32,
            Self::End => 0,
        }
    }

    #[inline]
    pub const fn has_skylight(self) -> bool {
        matches!(self, Self::Overworld | Self::End)
    }

    #[inline]
    pub const fn has_ceiling(self) -> bool {
        matches!(self, Self::Nether)
    }

    #[inline]
    pub const fn has_fixed_time(self) -> bool {
        matches!(self, Self::Nether | Self::End)
    }

    #[inline]
    pub const fn coordinate_scale(self) -> f64 {
        match self {
            Self::Nether => 8.0,
            Self::Overworld | Self::End => 1.0,
        }
    }

    /// `DimensionType.getTeleportationScale(from, to)`.
    #[inline]
    pub fn teleportation_scale(self, to: Self) -> f64 {
        self.coordinate_scale() / to.coordinate_scale()
    }

    /// Vanilla `minecraft:gameplay/water_evaporates` attribute.
    #[inline]
    pub const fn water_evaporates(self) -> bool {
        matches!(self, Self::Nether)
    }

    /// Vanilla `minecraft:gameplay/fast_lava` attribute.
    #[inline]
    pub const fn fast_lava(self) -> bool {
        matches!(self, Self::Nether)
    }

    /// Vanilla `minecraft:gameplay/bed_rule`: can sleep & set spawn without exploding.
    #[inline]
    pub const fn bed_works(self) -> bool {
        matches!(self, Self::Overworld)
    }

    /// Vanilla `minecraft:gameplay/respawn_anchor_works`.
    #[inline]
    pub const fn respawn_anchor_works(self) -> bool {
        matches!(self, Self::Nether)
    }

    /// Vanilla `has_ender_dragon_fight`.
    #[inline]
    pub const fn has_ender_dragon_fight(self) -> bool {
        matches!(self, Self::End)
    }

    /// Vanilla `minecraft:gameplay/nether_portal_spawns_piglin`.
    #[inline]
    pub const fn nether_portal_spawns_piglin(self) -> bool {
        matches!(self, Self::Overworld)
    }

    /// Vanilla `infiniburn` block tag short name.
    #[inline]
    pub const fn infiniburn_tag(self) -> &'static str {
        match self {
            Self::Overworld => "infiniburn_overworld",
            Self::Nether => "infiniburn_nether",
            Self::End => "infiniburn_end",
        }
    }

    /// Vanilla 26.3 storage directory under `world_dir`.
    #[inline]
    pub const fn storage_subpath(self) -> &'static str {
        match self {
            Self::Overworld => "dimensions/minecraft/overworld",
            Self::Nether => "dimensions/minecraft/the_nether",
            Self::End => "dimensions/minecraft/the_end",
        }
    }

    /// Legacy pre-26.3 dimension directory under `world_dir`.
    #[inline]
    pub const fn legacy_dir(self) -> Option<&'static str> {
        match self {
            Self::Overworld => None,
            Self::Nether => Some("DIM-1"),
            Self::End => Some("DIM1"),
        }
    }
}
