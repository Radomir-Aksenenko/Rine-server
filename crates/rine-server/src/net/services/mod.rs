//! Deep Vanilla 26.3 server networking & lifecycle services:
//! - [`permissions`]: Named `Permission` / `PermissionSet` / `LevelBasedPermissionSet`
//! - [`chat_crypto`]: `ProfilePublicKey`, `SignedMessageChain`, `SignedMessageValidator`, `C_PLAYER_CHAT`
//! - [`text_filter`]: `ServerTextFilter`, `FilteredText`, `FilterMask`
//! - [`lifecycle`]: Spawn protection, `pause-when-empty-seconds`, `status-heartbeat-interval`, `canPlayerLogin`
//! - [`notifications`]: `NotificationManager` / `NotificationService` (20 events)
//! - [`debug`]: `DebugSubscriptions`, `Gizmos`, `C_DEBUG_BLOCK/CHUNK/ENTITY_VALUE`, `C_DEBUG_EVENT`
//! - [`jsonrpc`]: `ManagementServer` (WebSocket + Bearer/Origin auth + JSON-RPC 2.0 + `JsonRpcNotificationService`)

pub mod chat_crypto;
pub mod debug;
pub mod jsonrpc;
pub mod lifecycle;
pub mod notifications;
pub mod permissions;
pub mod text_filter;
