//! Vanilla 26.3 named permission system (`net.minecraft.server.permissions`).
//!
//! Zero-allocation static enum representation matching `Permission`,
//! `Permission.Atom`, `Permission.HasCommandLevel`, `PermissionLevel`,
//! `PermissionSet`, `LevelBasedPermissionSet`, and `Permissions`.

use std::borrow::Cow;

/// Vanilla `net.minecraft.server.permissions.PermissionLevel`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
#[repr(u8)]
pub enum PermissionLevel {
    #[default]
    All = 0,
    Moderators = 1,
    Gamemasters = 2,
    Admins = 3,
    Owners = 4,
}

impl PermissionLevel {
    #[inline]
    pub const fn from_u8(level: u8) -> Self {
        match level {
            0 => Self::All,
            1 => Self::Moderators,
            2 => Self::Gamemasters,
            3 => Self::Admins,
            _ => Self::Owners,
        }
    }

    #[inline]
    pub const fn as_u8(self) -> u8 {
        self as u8
    }

    #[inline]
    pub const fn is_equal_or_higher_than(self, other: Self) -> bool {
        (self as u8) >= (other as u8)
    }

    #[inline]
    pub const fn name(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Moderators => "moderators",
            Self::Gamemasters => "gamemasters",
            Self::Admins => "admins",
            Self::Owners => "owners",
        }
    }
}

/// Vanilla `net.minecraft.server.permissions.Permission`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Permission {
    HasCommandLevel(PermissionLevel),
    Atom(Cow<'static, str>),
}

impl Permission {
    #[inline]
    pub const fn atom_static(id: &'static str) -> Self {
        Self::Atom(Cow::Borrowed(id))
    }

    pub fn atom(name: &str) -> Self {
        if name.contains(':') {
            Self::Atom(Cow::Owned(name.to_string()))
        } else {
            Self::Atom(Cow::Owned(format!("minecraft:{name}")))
        }
    }
}

/// Vanilla `net.minecraft.server.permissions.Permissions` constants.
pub struct Permissions;

impl Permissions {
    pub const COMMANDS_MODERATOR: Permission = Permission::HasCommandLevel(PermissionLevel::Moderators);
    pub const COMMANDS_GAMEMASTER: Permission = Permission::HasCommandLevel(PermissionLevel::Gamemasters);
    pub const COMMANDS_ADMIN: Permission = Permission::HasCommandLevel(PermissionLevel::Admins);
    pub const COMMANDS_OWNER: Permission = Permission::HasCommandLevel(PermissionLevel::Owners);

    pub const COMMANDS_ENTITY_SELECTORS: Permission =
        Permission::atom_static("minecraft:commands/entity_selectors");
    pub const CHAT_SEND_MESSAGES: Permission =
        Permission::atom_static("minecraft:chat/send_messages");
    pub const CHAT_SEND_COMMANDS: Permission =
        Permission::atom_static("minecraft:chat/send_commands");
    pub const CHAT_RECEIVE_PLAYER_MESSAGES: Permission =
        Permission::atom_static("minecraft:chat/receive_player_messages");
    pub const CHAT_RECEIVE_SYSTEM_MESSAGES: Permission =
        Permission::atom_static("minecraft:chat/receive_system_messages");

    pub const CHAT_PERMISSIONS: &'static [&'static str] = &[
        "minecraft:chat/send_messages",
        "minecraft:chat/send_commands",
        "minecraft:chat/receive_player_messages",
        "minecraft:chat/receive_system_messages",
    ];
}

/// Vanilla `net.minecraft.server.permissions.PermissionSet` & `LevelBasedPermissionSet`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionSet {
    None,
    All,
    Level(PermissionLevel),
    /// Level-based permissions plus a bitmask of granted built-in chat permissions:
    /// bit 0 = send_messages, bit 1 = send_commands, bit 2 = receive_player, bit 3 = receive_system.
    LevelWithChat {
        level: PermissionLevel,
        chat_mask: u8,
    },
    Atoms(Vec<Cow<'static, str>>),
    Union(Vec<PermissionSet>),
}

impl PermissionSet {
    pub const CHAT_SEND_MSG_BIT: u8 = 1 << 0;
    pub const CHAT_SEND_CMD_BIT: u8 = 1 << 1;
    pub const CHAT_RECV_PLAYER_BIT: u8 = 1 << 2;
    pub const CHAT_RECV_SYSTEM_BIT: u8 = 1 << 3;
    pub const CHAT_ALL_BITS: u8 = 0x0F;

    #[inline]
    pub const fn for_level(level: PermissionLevel) -> Self {
        Self::Level(level)
    }

    /// Builds a player's effective permission set from op level (0..=4) and
    /// `ClientInformation.chatVisibility` (`0 = FULL`, `1 = SYSTEM`, `2 = HIDDEN`).
    #[inline]
    pub const fn for_player(op_level: u8, chat_mode: i32) -> Self {
        let chat_mask = match chat_mode {
            0 => Self::CHAT_ALL_BITS,
            1 => Self::CHAT_SEND_CMD_BIT | Self::CHAT_RECV_SYSTEM_BIT,
            _ => Self::CHAT_SEND_CMD_BIT,
        };
        Self::LevelWithChat {
            level: PermissionLevel::from_u8(op_level),
            chat_mask,
        }
    }

    #[inline]
    pub fn has(&self, perm: &Permission) -> bool {
        self.has_permission(perm)
    }

    #[inline]
    pub fn level(&self) -> PermissionLevel {
        match self {
            Self::None | Self::Atoms(_) => PermissionLevel::All,
            Self::All => PermissionLevel::Owners,
            Self::Level(lvl) | Self::LevelWithChat { level: lvl, .. } => *lvl,
            Self::Union(sets) => sets
                .iter()
                .map(Self::level)
                .max()
                .unwrap_or(PermissionLevel::All),
        }
    }

    #[inline]
    pub fn has_permission(&self, perm: &Permission) -> bool {
        match self {
            Self::None => false,
            Self::All => true,
            Self::Level(lvl) => level_has_permission(*lvl, perm),
            Self::LevelWithChat { level, chat_mask } => {
                if level_has_permission(*level, perm) {
                    return true;
                }
                if let Permission::Atom(id) = perm {
                    return match id.as_ref() {
                        "minecraft:chat/send_messages" => (*chat_mask & Self::CHAT_SEND_MSG_BIT) != 0,
                        "minecraft:chat/send_commands" => (*chat_mask & Self::CHAT_SEND_CMD_BIT) != 0,
                        "minecraft:chat/receive_player_messages" => (*chat_mask & Self::CHAT_RECV_PLAYER_BIT) != 0,
                        "minecraft:chat/receive_system_messages" => (*chat_mask & Self::CHAT_RECV_SYSTEM_BIT) != 0,
                        _ => false,
                    };
                }
                false
            }
            Self::Atoms(list) => match perm {
                Permission::Atom(id) => list.iter().any(|a| a.as_ref() == id.as_ref()),
                Permission::HasCommandLevel(_) => false,
            },
            Self::Union(sets) => sets.iter().any(|s| s.has_permission(perm)),
        }
    }

    /// Vanilla `PermissionSet.union` / `LevelBasedPermissionSet.union`.
    pub fn union(self, other: Self) -> Self {
        match (self, other) {
            (Self::All, _) | (_, Self::All) => Self::All,
            (Self::None, b) => b,
            (a, Self::None) => a,
            (Self::Level(a), Self::Level(b)) => Self::Level(a.max(b)),
            (Self::Union(mut a), Self::Union(b)) => {
                a.extend(b);
                Self::Union(a)
            }
            (Self::Union(mut a), b) => {
                a.push(b);
                Self::Union(a)
            }
            (a, Self::Union(mut b)) => {
                b.push(a);
                Self::Union(b)
            }
            (a, b) => Self::Union(vec![a, b]),
        }
    }
}

#[inline]
fn level_has_permission(level: PermissionLevel, perm: &Permission) -> bool {
    match perm {
        Permission::HasCommandLevel(required) => level.is_equal_or_higher_than(*required),
        Permission::Atom(id) => {
            id.as_ref() == "minecraft:commands/entity_selectors"
                && level.is_equal_or_higher_than(PermissionLevel::Gamemasters)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_based_permissions_match_vanilla_26_3_spec() {
        let mod_set = PermissionSet::for_level(PermissionLevel::Moderators);
        assert!(mod_set.has_permission(&Permissions::COMMANDS_MODERATOR));
        assert!(!mod_set.has_permission(&Permissions::COMMANDS_GAMEMASTER));
        assert!(!mod_set.has_permission(&Permissions::COMMANDS_ENTITY_SELECTORS));

        let gm_set = PermissionSet::for_level(PermissionLevel::Gamemasters);
        assert!(gm_set.has_permission(&Permissions::COMMANDS_GAMEMASTER));
        assert!(gm_set.has_permission(&Permissions::COMMANDS_ENTITY_SELECTORS));
        assert!(!gm_set.has_permission(&Permissions::COMMANDS_ADMIN));

        let combined = mod_set.union(gm_set);
        assert_eq!(combined, PermissionSet::for_level(PermissionLevel::Gamemasters));
    }

    #[test]
    fn chat_permissions_respect_client_chat_visibility() {
        let full = PermissionSet::for_player(0, 0);
        assert!(full.has_permission(&Permissions::CHAT_SEND_MESSAGES));
        assert!(full.has_permission(&Permissions::CHAT_SEND_COMMANDS));
        assert!(full.has_permission(&Permissions::CHAT_RECEIVE_PLAYER_MESSAGES));
        assert!(full.has_permission(&Permissions::CHAT_RECEIVE_SYSTEM_MESSAGES));
        assert!(!full.has_permission(&Permissions::COMMANDS_ENTITY_SELECTORS));

        let system_only = PermissionSet::for_player(2, 1);
        assert!(!system_only.has_permission(&Permissions::CHAT_SEND_MESSAGES));
        assert!(system_only.has_permission(&Permissions::CHAT_SEND_COMMANDS));
        assert!(!system_only.has_permission(&Permissions::CHAT_RECEIVE_PLAYER_MESSAGES));
        assert!(system_only.has_permission(&Permissions::CHAT_RECEIVE_SYSTEM_MESSAGES));
        assert!(system_only.has_permission(&Permissions::COMMANDS_ENTITY_SELECTORS));

        let hidden = PermissionSet::for_player(0, 2);
        assert!(!hidden.has_permission(&Permissions::CHAT_SEND_MESSAGES));
        assert!(!hidden.has_permission(&Permissions::CHAT_RECEIVE_PLAYER_MESSAGES));
        assert!(!hidden.has_permission(&Permissions::CHAT_RECEIVE_SYSTEM_MESSAGES));
        assert!(hidden.has_permission(&Permissions::CHAT_SEND_COMMANDS));
    }

    #[test]
    fn custom_atom_union_works() {
        let custom = Permission::atom("custom/feature");
        assert_eq!(custom, Permission::Atom(Cow::Borrowed("minecraft:custom/feature")));
        let set = PermissionSet::for_level(PermissionLevel::All)
            .union(PermissionSet::Atoms(vec![Cow::Borrowed("minecraft:custom/feature")]));
        assert!(set.has_permission(&custom));
        assert!(!set.has_permission(&Permissions::COMMANDS_OWNER));
    }
}
