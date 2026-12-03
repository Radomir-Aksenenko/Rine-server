//! Vanilla 26.3 cryptographic chat signing & validation:
//! - `ProfilePublicKey` (Mojang RSA-SHA1 root key verification + 8h grace period)
//! - `SignedMessageLink` & `SignedMessageBody` exact signature byte layout
//! - `SignedMessageChain` decoder (`unsigned` / `signed` + `DecodeError` keys)
//! - `SignedMessageValidator` (`AcceptUnsigned`, `RejectAll`, `KeyBased`)
//! - `ClientboundPlayerChatPacket` (`play::C_PLAYER_CHAT`, id 66) formatter
//!   with `minecraft:chat` (`chat_type = 0`), display name, `FilterMask`,
//!   and `MessageSignatureCache` packing.

use crate::net::packets::{player_chat, FilterMask, PackedSignature};
use crate::net::services::text_filter::OwnedFilterMask;
use base64::Engine;
use bytes::BytesMut;
use parking_lot::RwLock;
use rine_protocol::crypt;
use rine_protocol::text::Text;
use rine_protocol::{ProtoError, Reader};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::sync::OnceLock;
use uuid::Uuid;

/// Vanilla AuthLib endpoint returning Mojang `playerCertificateKeys` X.509 DER public keys.
pub const MOJANG_PUBLIC_KEYS_URL: &str = "https://api.minecraftservices.com/publickeys";

static MOJANG_PROFILE_KEYS: OnceLock<RwLock<Vec<Vec<u8>>>> = OnceLock::new();

fn mojang_keys_store() -> &'static RwLock<Vec<Vec<u8>>> {
    MOJANG_PROFILE_KEYS.get_or_init(|| RwLock::new(Vec::new()))
}

/// Returns the currently loaded Mojang Yggdrasil profile-key root CA public keys (X.509 DER).
pub fn mojang_profile_public_keys_der() -> Vec<Vec<u8>> {
    mojang_keys_store().read().clone()
}

/// Configures trusted Mojang / custom Yggdrasil profile-key root CA public keys (X.509 DER).
/// Malformed DER entries are ignored.
pub fn set_mojang_profile_public_keys_der(keys: Vec<Vec<u8>>) {
    let valid: Vec<Vec<u8>> = keys
        .into_iter()
        .filter(|der| crypt::is_valid_public_key_der(der))
        .collect();
    *mojang_keys_store().write() = valid;
}

/// Parses Mojang `MinecraftServicesKeyInfo.KeySetResponse` JSON
/// (`{"playerCertificateKeys":[{"publicKey":"<base64 DER>"}, ...]}`).
pub fn parse_mojang_public_keys_json(body: &str) -> Vec<Vec<u8>> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let Some(arr) = val.get("playerCertificateKeys").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    let mut out = Vec::with_capacity(arr.len());
    for entry in arr {
        let Some(raw_b64) = entry.get("publicKey").and_then(|v| v.as_str()) else {
            continue;
        };
        let compact: String = raw_b64.chars().filter(|c| !c.is_ascii_whitespace()).collect();
        if let Ok(der) = base64::engine::general_purpose::STANDARD.decode(compact) {
            if crypt::is_valid_public_key_der(&der) {
                out.push(der);
            }
        }
    }
    out
}

/// Fetches Mojang `playerCertificateKeys` off-tick and caches valid DER keys globally.
pub async fn fetch_mojang_profile_public_keys(url: &str) -> Vec<Vec<u8>> {
    let Ok(client) = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
    else {
        return Vec::new();
    };
    let Ok(resp) = client.get(url).send().await else {
        tracing::warn!("Failed to fetch Mojang profile public keys from {url}");
        return Vec::new();
    };
    if !resp.status().is_success() {
        tracing::warn!("Mojang profile public keys endpoint returned HTTP {}", resp.status());
        return Vec::new();
    }
    let Ok(body) = resp.text().await else {
        return Vec::new();
    };
    let keys = parse_mojang_public_keys_json(&body);
    if !keys.is_empty() {
        tracing::info!("Loaded {} Mojang profile public key(s)", keys.len());
        set_mojang_profile_public_keys_der(keys.clone());
    }
    keys
}

/// Vanilla `LastSeenMessages.LAST_SEEN_MESSAGES_MAX_LENGTH`.
pub const LAST_SEEN_WINDOW: usize = 20;
/// Vanilla `MessageSignature.BYTES`.
pub const MESSAGE_SIGNATURE_BYTES: usize = 256;
/// Vanilla `MessageSignatureCache.DEFAULT_CAPACITY`.
pub const SIGNATURE_CACHE_CAPACITY: usize = 128;

/// Fixed 256-byte chat message signature (`MessageSignature`).
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct MessageSignature(pub [u8; MESSAGE_SIGNATURE_BYTES]);

impl std::fmt::Debug for MessageSignature {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MessageSignature({:02x}{:02x}..)", self.0[0], self.0[1])
    }
}

impl MessageSignature {
    /// Vanilla `MessageSignature.checksum()` = Java `Arrays.hashCode(byte[])`.
    #[inline]
    pub fn checksum(&self) -> i32 {
        let mut h: i32 = 1;
        for &b in &self.0 {
            h = h.wrapping_mul(31).wrapping_add(b as i8 as i32);
        }
        h
    }
}

/// Wire representation of `LastSeenMessages.Update`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LastSeenUpdate {
    pub offset: i32,
    /// Fixed 20-bit BitSet in little-endian bit order (`byte[3]`).
    pub acknowledged: u32,
    pub checksum: i8,
}

impl LastSeenUpdate {
    pub fn read(r: &mut Reader) -> Result<Self, ProtoError> {
        let offset = r.varint()?;
        let bits = r.bytes(3)?;
        let raw = (bits[0] as u32) | ((bits[1] as u32) << 8) | ((bits[2] as u32) << 16);
        let checksum = r.i8()?;
        Ok(Self { offset, acknowledged: raw, checksum })
    }

    /// Vanilla `LastSeenMessages.computeChecksum` + `Update.verifyChecksum`.
    pub fn verify_checksum(&self, entries: &[MessageSignature]) -> bool {
        if self.checksum == 0 {
            return true;
        }
        let mut sum: i32 = 1;
        for e in entries {
            sum = sum.wrapping_mul(31).wrapping_add(e.checksum());
        }
        let b = sum as i8;
        let expected = if b == 0 { 1 } else { b };
        self.checksum == expected
    }
}

#[derive(Clone)]
struct TrackedEntry {
    signature: MessageSignature,
    pending: bool,
}

/// Exact port of vanilla `net.minecraft.network.chat.LastSeenMessagesValidator`.
pub struct LastSeenValidator {
    window: usize,
    tracked: VecDeque<Option<TrackedEntry>>,
    last_pending: Option<MessageSignature>,
}

impl Default for LastSeenValidator {
    fn default() -> Self {
        Self::new(LAST_SEEN_WINDOW)
    }
}

impl LastSeenValidator {
    pub fn new(window: usize) -> Self {
        let mut tracked = VecDeque::with_capacity(window + 16);
        for _ in 0..window {
            tracked.push_back(None);
        }
        Self { window, tracked, last_pending: None }
    }

    /// Adds an outbound signed chat signature to the pending tail (`addPending`).
    pub fn add_pending(&mut self, sig: MessageSignature) {
        if self.last_pending.as_ref() != Some(&sig) {
            self.last_pending = Some(sig.clone());
            self.tracked.push_back(Some(TrackedEntry { signature: sig, pending: true }));
        }
    }

    #[inline]
    pub fn tracked_count(&self) -> usize {
        self.tracked.len()
    }

    /// Advances the sliding window by `offset` (`applyOffset`, used by `S_CHAT_ACK`).
    pub fn apply_offset(&mut self, offset: i32) -> Result<(), &'static str> {
        let max_offset = self.tracked.len().saturating_sub(self.window);
        if offset < 0 || (offset as usize) > max_offset {
            return Err("invalid last seen offset");
        }
        for _ in 0..offset {
            self.tracked.pop_front();
        }
        Ok(())
    }

    /// Validates and applies a `LastSeenMessages.Update` (`applyUpdate`).
    pub fn apply_update(&mut self, update: LastSeenUpdate) -> Result<Vec<MessageSignature>, &'static str> {
        self.apply_offset(update.offset)?;
        if (update.acknowledged >> self.window) != 0 {
            return Err("last seen bitset exceeds window size");
        }
        let mut result = Vec::new();
        for i in 0..self.window {
            let acked = ((update.acknowledged >> i) & 1) != 0;
            let slot = self.tracked.get_mut(i).ok_or("last seen window corrupted")?;
            if acked {
                match slot {
                    Some(entry) => {
                        entry.pending = false;
                        result.push(entry.signature.clone());
                    }
                    None => return Err("acknowledged unknown or ignored message"),
                }
            } else {
                if let Some(entry) = slot {
                    if !entry.pending {
                        return Err("ignored previously acknowledged message");
                    }
                }
                *slot = None;
            }
        }
        if !update.verify_checksum(&result) {
            return Err("last seen checksum mismatch");
        }
        Ok(result)
    }
}

/// Exact port of vanilla `net.minecraft.network.chat.MessageSignatureCache` (128 slots).
pub struct MessageSignatureCache {
    entries: Vec<Option<MessageSignature>>,
}

impl Default for MessageSignatureCache {
    fn default() -> Self {
        Self::new(SIGNATURE_CACHE_CAPACITY)
    }
}

impl MessageSignatureCache {
    pub fn new(capacity: usize) -> Self {
        Self { entries: vec![None; capacity] }
    }

    pub fn pack(&self, sig: &MessageSignature) -> Option<i32> {
        self.entries
            .iter()
            .position(|e| e.as_ref() == Some(sig))
            .map(|i| i as i32)
    }

    pub fn unpack(&self, id: i32) -> Option<&MessageSignature> {
        if id < 0 {
            return None;
        }
        self.entries.get(id as usize).and_then(|e| e.as_ref())
    }

    pub fn push(&mut self, last_seen: &[MessageSignature], signature: Option<&MessageSignature>) {
        let mut queue: VecDeque<MessageSignature> = VecDeque::with_capacity(last_seen.len() + 1);
        for s in last_seen {
            queue.push_back(s.clone());
        }
        if let Some(s) = signature {
            queue.push_back(s.clone());
        }
        let mut seen = ahash::AHashSet::with_capacity(queue.len());
        for s in &queue {
            seen.insert(s.clone());
        }
        for slot in &mut self.entries {
            let Some(next) = queue.pop_back() else { break };
            let prev = slot.replace(next);
            if let Some(p) = prev {
                if !seen.contains(&p) {
                    queue.push_front(p);
                }
            }
        }
    }
}

/// Parsed `ServerboundChatSessionUpdatePacket` (`RemoteChatSession.Data`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteChatSessionData {
    pub session_id: Uuid,
    pub expires_at_ms: i64,
    pub public_key_der: Vec<u8>,
    pub key_signature: Vec<u8>,
}

impl RemoteChatSessionData {
    pub fn read(r: &mut Reader) -> Result<Self, ProtoError> {
        let session_id = r.uuid()?;
        let expires_at_ms = r.i64()?;
        let public_key_der = r.byte_array(512)?.to_vec();
        let key_signature = r.byte_array(4096)?.to_vec();
        Ok(Self { session_id, expires_at_ms, public_key_der, key_signature })
    }

    pub fn has_valid_rsa_key(&self) -> bool {
        rine_protocol::crypt::is_valid_public_key_der(&self.public_key_der)
    }

    pub fn is_expired_at(&self, now_ms: i64) -> bool {
        self.expires_at_ms < now_ms
    }

    /// Vanilla `ProfilePublicKey.Data.signedPayload(UUID)`:
    /// big-endian `uuid_msb (8) || uuid_lsb (8) || expires_at_ms (8) || key_der`.
    pub fn signed_payload(&self, profile_id: Uuid) -> Vec<u8> {
        let mut out = Vec::with_capacity(24 + self.public_key_der.len());
        out.extend_from_slice(profile_id.as_bytes());
        out.extend_from_slice(&self.expires_at_ms.to_be_bytes());
        out.extend_from_slice(&self.public_key_der);
        out
    }
}

/// Vanilla `ProfilePublicKey.EXPIRY_GRACE_PERIOD` = 8 hours in milliseconds.
pub const PROFILE_KEY_GRACE_MS: i64 = 8 * 60 * 60 * 1000;
/// Vanilla `PlayerChatMessage.MESSAGE_EXPIRES_AFTER_SERVER` = 5 minutes in ms.
pub const MESSAGE_EXPIRES_SERVER_MS: i64 = 5 * 60 * 1000;
/// Vanilla `minecraft:chat` registry ID in `datapack_registries.json` (`minecraft:chat_type`).
pub const CHAT_TYPE_CHAT: u32 = 0;

/// Vanilla `SignedMessageChain.DecodeException` & `LastSeenMessagesValidator` translation keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChatDecodeError {
    MissingProfileKey,
    ChainBroken,
    ExpiredProfileKey,
    InvalidSignature,
    OutOfOrderChat,
    InvalidCommandSignature,
    ValidationFailed,
}

impl ChatDecodeError {
    #[inline]
    pub const fn translation_key(self) -> &'static str {
        match self {
            Self::MissingProfileKey => "chat.disabled.missingProfileKey",
            Self::ChainBroken => "chat.disabled.chain_broken",
            Self::ExpiredProfileKey => "chat.disabled.expiredProfileKey",
            Self::InvalidSignature => "chat.disabled.invalid_signature",
            Self::OutOfOrderChat => "chat.disabled.out_of_order_chat",
            Self::InvalidCommandSignature => "chat.disabled.invalid_command_signature",
            Self::ValidationFailed => "multiplayer.disconnect.chat_validation_failed",
        }
    }

    /// Returns `true` when vanilla kicks the client rather than sending a red warning
    /// (`ServerGamePacketListenerImpl.handleMessageDecodeFailure` L2525-2528 vs
    /// `unpackAndApplyLastSeen` L2611 / fatal broken chain).
    #[inline]
    pub const fn should_disconnect(self) -> bool {
        matches!(self, Self::ChainBroken | Self::ValidationFailed)
    }
}

/// Vanilla `net.minecraft.network.chat.SignedMessageLink`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SignedMessageLink {
    pub index: i32,
    pub sender: Uuid,
    pub session_id: Uuid,
}

impl SignedMessageLink {
    #[inline]
    pub const fn root(sender: Uuid, session_id: Uuid) -> Self {
        Self { index: 0, sender, session_id }
    }

    #[inline]
    pub const fn unsigned(sender: Uuid) -> Self {
        Self::root(sender, Uuid::nil())
    }

    #[inline]
    pub const fn advance(self) -> Option<Self> {
        if self.index == i32::MAX {
            None
        } else {
            Some(Self { index: self.index + 1, sender: self.sender, session_id: self.session_id })
        }
    }

    #[inline]
    pub fn is_descendant_of(self, prev: Self) -> bool {
        self.index > prev.index && self.sender == prev.sender && self.session_id == prev.session_id
    }

    pub fn update_hash(&self, h: &mut Sha256) {
        h.update(self.sender.as_bytes());
        h.update(self.session_id.as_bytes());
        h.update(self.index.to_be_bytes());
    }
}

/// Vanilla `net.minecraft.network.chat.SignedMessageBody`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedMessageBody {
    pub content: String,
    pub timestamp_ms: i64,
    pub salt: i64,
    pub last_seen: Vec<MessageSignature>,
}

impl SignedMessageBody {
    /// Matches `SignedMessageBody.updateSignature`:
    /// `salt (i64 BE) || epoch_seconds (i64 BE) || utf8_len (i32 BE) || utf8 || last_seen_len (i32 BE) || sigs`.
    pub fn update_hash(&self, h: &mut Sha256) {
        h.update(self.salt.to_be_bytes());
        let epoch_secs = self.timestamp_ms.div_euclid(1000);
        h.update(epoch_secs.to_be_bytes());
        let bytes = self.content.as_bytes();
        h.update((bytes.len() as i32).to_be_bytes());
        h.update(bytes);
        h.update((self.last_seen.len() as i32).to_be_bytes());
        for sig in &self.last_seen {
            h.update(sig.0);
        }
    }
}

/// Computes the exact SHA-256 digest signed by Vanilla `PlayerChatMessage.updateSignature`:
/// `1i32 BE || SignedMessageLink || SignedMessageBody`.
pub fn message_signature_digest(link: &SignedMessageLink, body: &SignedMessageBody) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(1i32.to_be_bytes());
    link.update_hash(&mut h);
    body.update_hash(&mut h);
    h.finalize().into()
}

/// Validated `ProfilePublicKey` (`net.minecraft.world.entity.player.ProfilePublicKey`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfilePublicKey {
    pub data: RemoteChatSessionData,
}

impl ProfilePublicKey {
    /// Validates `data.key_signature` against one of the trusted Mojang root keys
    /// (`SHA1withRSA` over `ProfilePublicKey.Data.signedPayload(profile_id)`),
    /// or structural RSA validity when `trusted_root_keys_der` is empty (offline/local test mode).
    pub fn create_validated(
        profile_id: Uuid,
        data: RemoteChatSessionData,
        trusted_root_keys_der: &[&[u8]],
        now_ms: i64,
    ) -> Result<Self, &'static str> {
        Self::create_validated_strict(profile_id, data, trusted_root_keys_der, false, now_ms)
    }

    /// Validates `ProfilePublicKey.Data` with explicit strict CA enforcement.
    /// When `require_trusted_signature` is `true` (e.g. `online_mode && enforce_secure_profile`),
    /// an empty `trusted_root_keys_der` or failed `SHA1withRSA` signature always rejects with
    /// `multiplayer.disconnect.invalid_public_key_signature`.
    pub fn create_validated_strict(
        profile_id: Uuid,
        data: RemoteChatSessionData,
        trusted_root_keys_der: &[&[u8]],
        require_trusted_signature: bool,
        now_ms: i64,
    ) -> Result<Self, &'static str> {
        if !data.has_valid_rsa_key() {
            return Err("multiplayer.disconnect.invalid_public_key_signature");
        }
        if data.expires_at_ms.saturating_add(PROFILE_KEY_GRACE_MS) < now_ms {
            return Err("multiplayer.disconnect.expired_public_key");
        }
        if !trusted_root_keys_der.is_empty() {
            let payload = data.signed_payload(profile_id);
            let ok = trusted_root_keys_der
                .iter()
                .any(|root| crypt::verify_pkcs1v15_sha1(root, &payload, &data.key_signature));
            if !ok {
                return Err("multiplayer.disconnect.invalid_public_key_signature");
            }
        } else if require_trusted_signature {
            return Err("multiplayer.disconnect.invalid_public_key_signature");
        }
        Ok(Self { data })
    }

    #[inline]
    pub fn has_expired_at(&self, now_ms: i64) -> bool {
        self.data.expires_at_ms < now_ms
    }

    pub fn verify_message(&self, link: &SignedMessageLink, body: &SignedMessageBody, sig: &MessageSignature) -> bool {
        let digest = message_signature_digest(link, body);
        crypt::verify_pkcs1v15_sha256_digest(&self.data.public_key_der, &digest, &sig.0)
    }
}

/// Unpacked & validated chat message (`net.minecraft.network.chat.PlayerChatMessage`).
#[derive(Debug, Clone)]
pub struct VerifiedChatMessage {
    pub link: SignedMessageLink,
    pub signature: Option<MessageSignature>,
    pub body: SignedMessageBody,
    pub unsigned_content: Option<Text>,
    pub filter_mask: OwnedFilterMask,
}

/// Exact port of Vanilla `SignedMessageChain.Decoder` (signed & unsigned modes).
#[derive(Debug, Clone)]
pub struct SignedMessageChainDecoder {
    sender: Uuid,
    profile_key: Option<ProfilePublicKey>,
    next_link: Option<SignedMessageLink>,
    last_timestamp_ms: i64,
}

impl SignedMessageChainDecoder {
    pub fn unsigned(sender: Uuid) -> Self {
        Self {
            sender,
            profile_key: None,
            next_link: Some(SignedMessageLink::unsigned(sender)),
            last_timestamp_ms: i64::MIN,
        }
    }

    pub fn signed(sender: Uuid, key: ProfilePublicKey) -> Self {
        let sid = key.data.session_id;
        Self {
            sender,
            profile_key: Some(key),
            next_link: Some(SignedMessageLink::root(sender, sid)),
            last_timestamp_ms: i64::MIN,
        }
    }

    #[inline]
    pub fn has_session(&self) -> bool {
        self.profile_key.is_some()
    }

    pub fn set_chain_broken(&mut self) {
        self.next_link = None;
    }

    /// Unpacks and cryptographically validates a chat message (`SignedMessageChain.Decoder.unpack`).
    pub fn unpack(
        &mut self,
        signature: Option<MessageSignature>,
        body: SignedMessageBody,
        enforce_secure_profile: bool,
        now_ms: i64,
    ) -> Result<VerifiedChatMessage, ChatDecodeError> {
        let Some(ref key) = self.profile_key else {
            if enforce_secure_profile {
                return Err(ChatDecodeError::MissingProfileKey);
            }
            return Ok(VerifiedChatMessage {
                link: SignedMessageLink::unsigned(self.sender),
                signature: None,
                body,
                unsigned_content: None,
                filter_mask: OwnedFilterMask::PassThrough,
            });
        };

        let Some(sig) = signature else {
            return Err(ChatDecodeError::MissingProfileKey);
        };
        if key.has_expired_at(now_ms) {
            return Err(ChatDecodeError::ExpiredProfileKey);
        }
        let Some(link) = self.next_link else {
            return Err(ChatDecodeError::ChainBroken);
        };
        if body.timestamp_ms < self.last_timestamp_ms {
            self.set_chain_broken();
            return Err(ChatDecodeError::OutOfOrderChat);
        }
        self.last_timestamp_ms = body.timestamp_ms;
        if !key.verify_message(&link, &body, &sig) {
            self.set_chain_broken();
            return Err(ChatDecodeError::InvalidSignature);
        }
        if now_ms.saturating_sub(body.timestamp_ms) > MESSAGE_EXPIRES_SERVER_MS {
            tracing::warn!(
                "Received expired chat: '{}'. Is the client/server system time unsynchronized?",
                body.content
            );
        }
        self.next_link = link.advance();
        Ok(VerifiedChatMessage {
            link,
            signature: Some(sig),
            body,
            unsigned_content: None,
            filter_mask: OwnedFilterMask::PassThrough,
        })
    }
}

/// Vanilla `SignedMessageValidator` (`ACCEPT_UNSIGNED`, `REJECT_ALL`, `KeyBased`).
#[derive(Debug, Clone)]
pub enum SignedMessageValidator {
    AcceptUnsigned,
    RejectAll,
    KeyBased {
        key: ProfilePublicKey,
        last_link: Option<SignedMessageLink>,
        chain_valid: bool,
    },
}

impl SignedMessageValidator {
    pub fn key_based(key: ProfilePublicKey) -> Self {
        Self::KeyBased { key, last_link: None, chain_valid: true }
    }

    pub fn update_and_validate(&mut self, mut msg: VerifiedChatMessage, now_ms: i64) -> Option<VerifiedChatMessage> {
        match self {
            Self::AcceptUnsigned => {
                msg.signature = None;
                Some(msg)
            }
            Self::RejectAll => None,
            Self::KeyBased { key, last_link, chain_valid } => {
                if !*chain_valid || key.has_expired_at(now_ms) {
                    *chain_valid = false;
                    return None;
                }
                let Some(ref sig) = msg.signature else {
                    *chain_valid = false;
                    return None;
                };
                if !key.verify_message(&msg.link, &msg.body, sig) {
                    *chain_valid = false;
                    return None;
                }
                if let Some(prev) = last_link {
                    if !msg.link.is_descendant_of(*prev) {
                        *chain_valid = false;
                        return None;
                    }
                }
                *last_link = Some(msg.link);
                Some(msg)
            }
        }
    }
}

/// Encodes a Vanilla 26.3 `ClientboundPlayerChatPacket` (`play::C_PLAYER_CHAT`, id 66)
/// using `chat_type_registry_id` (`0 = minecraft:chat`), formatted `sender_display_name`
/// (with team prefix/suffix/color), viewer-specific `FilterMask`, and `MessageSignatureCache`.
#[allow(clippy::too_many_arguments)]
pub fn build_player_chat_packet(
    global_index: i32,
    msg: &VerifiedChatMessage,
    viewer_sig_cache: &MessageSignatureCache,
    viewer_text_filtering: bool,
    chat_type_registry_id: u32,
    sender_display_name: &Text,
    target_display_name: Option<&Text>,
) -> BytesMut {
    let mut packed: Vec<PackedSignature<'_>> = Vec::with_capacity(msg.body.last_seen.len().min(20));
    for s in msg.body.last_seen.iter().take(20) {
        if let Some(id) = viewer_sig_cache.pack(s) {
            packed.push(PackedSignature::Cached(id));
        } else {
            packed.push(PackedSignature::Full(&s.0));
        }
    }
    let mask = if viewer_text_filtering {
        msg.filter_mask.as_packet_mask()
    } else {
        FilterMask::PassThrough
    };
    player_chat(
        global_index,
        msg.link.sender,
        msg.link.index,
        msg.signature.as_ref().map(|s| &s.0),
        &msg.body.content,
        msg.body.timestamp_ms,
        msg.body.salt,
        &packed,
        msg.unsigned_content.as_ref(),
        mask,
        chat_type_registry_id,
        sender_display_name,
        target_display_name,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use rine_protocol::ids::play::C_PLAYER_CHAT;
    use rine_protocol::Reader;

    #[test]
    fn signed_message_chain_verifies_rsa_sha256_signatures_and_rejects_tampering() {
        let sender = Uuid::new_v4();
        let session_id = Uuid::new_v4();
        let now_ms = 1_750_000_000_000i64;

        // Generate a Mojang-style root key + player 2048-bit RSA key
        let root_ca = crypt::RsaSigningKey::generate(1024).unwrap();
        let player_key = crypt::RsaSigningKey::generate(2048).unwrap();

        let expires_at_ms = now_ms + 3_600_000;
        let mut session_data = RemoteChatSessionData {
            session_id,
            expires_at_ms,
            public_key_der: player_key.public_key_der().to_vec(),
            key_signature: Vec::new(),
        };
        let cert_payload = session_data.signed_payload(sender);
        session_data.key_signature = root_ca.sign_pkcs1v15_sha1(&cert_payload).unwrap();

        // Validated against root CA succeeds; wrong root fails
        let wrong_ca = crypt::RsaSigningKey::generate(1024).unwrap();
        assert!(ProfilePublicKey::create_validated(
            sender,
            session_data.clone(),
            &[wrong_ca.public_key_der()],
            now_ms,
        )
        .is_err());

        let ppk = ProfilePublicKey::create_validated(
            sender,
            session_data,
            &[root_ca.public_key_der()],
            now_ms,
        )
        .expect("root-signed ProfilePublicKey valid");

        // Unsigned decoder with enforce_secure_profile = true rejects
        let mut unsigned_dec = SignedMessageChainDecoder::unsigned(sender);
        let body0 = SignedMessageBody {
            content: "hello".into(),
            timestamp_ms: now_ms,
            salt: 42,
            last_seen: Vec::new(),
        };
        assert_eq!(
            unsigned_dec.unpack(None, body0.clone(), true, now_ms).unwrap_err(),
            ChatDecodeError::MissingProfileKey
        );
        assert!(unsigned_dec.unpack(None, body0.clone(), false, now_ms).is_ok());

        // Signed decoder verifies 2 chained messages
        let mut dec = SignedMessageChainDecoder::signed(sender, ppk.clone());
        let mut validator = SignedMessageValidator::key_based(ppk);

        let link0 = SignedMessageLink::root(sender, session_id);
        let dig0 = message_signature_digest(&link0, &body0);
        let sig0_bytes: [u8; 256] = player_key.sign_pkcs1v15_sha256_digest(&dig0).unwrap().try_into().unwrap();
        let msg0 = dec
            .unpack(Some(MessageSignature(sig0_bytes)), body0, true, now_ms)
            .expect("msg 0 valid");
        let msg0 = validator.update_and_validate(msg0, now_ms).expect("validator accepts msg 0");

        let body1 = SignedMessageBody {
            content: "second".into(),
            timestamp_ms: now_ms + 1000,
            salt: 99,
            last_seen: vec![MessageSignature(sig0_bytes)],
        };
        let link1 = link0.advance().unwrap();
        let dig1 = message_signature_digest(&link1, &body1);
        let sig1_bytes: [u8; 256] = player_key.sign_pkcs1v15_sha256_digest(&dig1).unwrap().try_into().unwrap();
        let msg1 = dec
            .unpack(Some(MessageSignature(sig1_bytes)), body1, true, now_ms + 1000)
            .expect("msg 1 valid");
        assert!(validator.update_and_validate(msg1.clone(), now_ms + 1000).is_some());

        // Tampered content breaks chain with InvalidSignature
        let tampered_body = SignedMessageBody {
            content: "tampered".into(),
            timestamp_ms: now_ms + 2000,
            salt: 1,
            last_seen: Vec::new(),
        };
        assert_eq!(
            dec.unpack(Some(MessageSignature(sig1_bytes)), tampered_body, true, now_ms + 2000).unwrap_err(),
            ChatDecodeError::InvalidSignature
        );

        // Build C_PLAYER_CHAT packet & verify wire layout
        let mut cache = MessageSignatureCache::default();
        cache.push(&[], Some(&MessageSignature(sig0_bytes)));
        let pkt = build_player_chat_packet(
            1,
            &msg1,
            &cache,
            false,
            CHAT_TYPE_CHAT,
            &Text::plain("Steve"),
            None,
        );
        let mut r = Reader::new(&pkt);
        assert_eq!(r.varint().unwrap(), C_PLAYER_CHAT);
        assert_eq!(r.varint().unwrap(), 1); // global_index
        assert_eq!(r.uuid().unwrap(), sender);
        assert_eq!(r.varint().unwrap(), 1); // link index
        assert!(r.bool().unwrap()); // has signature
        assert_eq!(r.bytes(256).unwrap(), &sig1_bytes);
        assert_eq!(r.string(256).unwrap(), "second");
        let _ = msg0;
    }

    #[test]
    fn mojang_public_keys_json_strict_enforcement_and_decode_error_classification() {
        let ca = crypt::RsaSigningKey::generate(1024).unwrap();
        let player = crypt::RsaSigningKey::generate(2048).unwrap();
        let b64 = base64::engine::general_purpose::STANDARD.encode(ca.public_key_der());
        let json = serde_json::json!({
            "playerCertificateKeys": [{ "publicKey": b64 }, { "publicKey": "not-valid-der" }]
        })
        .to_string();
        let parsed = parse_mojang_public_keys_json(&json);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0], ca.public_key_der());

        let uid = Uuid::new_v4();
        let now_ms = 1_750_000_000_000i64;
        let unsigned_data = RemoteChatSessionData {
            session_id: Uuid::new_v4(),
            expires_at_ms: now_ms + 3_600_000,
            public_key_der: player.public_key_der().to_vec(),
            key_signature: vec![1, 2, 3, 4],
        };
        // Strict online mode rejects unsigned/forged key even if no root keys are loaded
        assert_eq!(
            ProfilePublicKey::create_validated_strict(uid, unsigned_data.clone(), &[], true, now_ms)
                .unwrap_err(),
            "multiplayer.disconnect.invalid_public_key_signature"
        );
        // Offline/test mode accepts structurally valid key
        assert!(ProfilePublicKey::create_validated_strict(uid, unsigned_data, &[], false, now_ms).is_ok());

        // Error classification matches ServerGamePacketListenerImpl.java:2525-2528 & 2611
        assert!(!ChatDecodeError::ExpiredProfileKey.should_disconnect());
        assert!(!ChatDecodeError::OutOfOrderChat.should_disconnect());
        assert!(!ChatDecodeError::InvalidSignature.should_disconnect());
        assert!(!ChatDecodeError::MissingProfileKey.should_disconnect());
        assert!(!ChatDecodeError::InvalidCommandSignature.should_disconnect());
        assert!(ChatDecodeError::ChainBroken.should_disconnect());
        assert!(ChatDecodeError::ValidationFailed.should_disconnect());
        assert_eq!(
            ChatDecodeError::ValidationFailed.translation_key(),
            "multiplayer.disconnect.chat_validation_failed"
        );
    }
}
