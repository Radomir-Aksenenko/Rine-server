//! Play-phase protocol session state (`PlaySession`) for a connected player.
//!
//! Deep module encapsulating vanilla `ServerCommonPacketListenerImpl` and
//! `ServerGamePacketListenerImpl` protocol subsystems behind a narrow,
//! zero-allocation-per-tick interface:
//! - Chat & command spam throttling (`TickThrottler`, `disconnect.spam`)
//! - Play-phase cookies (`C_COOKIE_REQUEST`, `C_STORE_COOKIE`, `S_COOKIE_RESPONSE`)
//! - Plugin channels (`minecraft:register`/`unregister`, `C_CUSTOM_PAYLOAD`/`S_CUSTOM_PAYLOAD`)
//! - Play-phase `C_PING` / `S_PONG` correlation
//! - Play-phase resource packs (`C_RESOURCE_PACK_PUSH`, `C_RESOURCE_PACK_POP`, `S_RESOURCE_PACK`)
//! - Dialog tracking & `S_CUSTOM_CLICK_ACTION`
//! - Reconfiguration handshake (`C_START_CONFIGURATION` / `S_CONFIGURATION_ACKNOWLEDGED`)
//! - `LastSeenMessagesValidator`, `MessageSignatureCache`, `RemoteChatSession`, `C_DELETE_CHAT`
//! - Full 7-bit `PlayerInput` (`S_PLAYER_INPUT`), boat paddles (`S_PADDLE_BOAT`),
//!   debug subscriptions (`S_DEBUG_SUBSCRIPTION_REQUEST`), and spectator camera state.

use crate::net::packets::{
    ParsedPlaceRecipe, ParsedRecipeBookChangeSettings, ParsedRecipeBookSeenRecipe,
    ParsedSetCommandMinecart, ParsedSetTestBlock, ParsedTestInstanceBlockAction,
    RecipeBookSettings, RecipeBookType, TestInstanceBlockAction,
};
use crate::net::services::chat_crypto::{
    build_player_chat_packet, ChatDecodeError, ProfilePublicKey, SignedMessageBody,
    SignedMessageChainDecoder, SignedMessageValidator, VerifiedChatMessage, CHAT_TYPE_CHAT,
};
pub use crate::net::services::chat_crypto::{
    LastSeenUpdate, LastSeenValidator, MessageSignature, MessageSignatureCache,
    RemoteChatSessionData, MESSAGE_SIGNATURE_BYTES,
};
use crate::net::services::permissions::PermissionSet;
use crate::net::session::{CookieSession, PingTracker, PluginChannels, ResourcePackAction};
use crate::out;
use ahash::AHashMap;
use bytes::BytesMut;
use rine_protocol::nbt::Tag;
use rine_protocol::text::Text;
use rine_protocol::{ProtoError, Reader};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

// ---------------------------------------------------------------------------
// Vanilla TickThrottler (`net.minecraft.util.TickThrottler`)
// ---------------------------------------------------------------------------

/// Per-player tick-decayed spam throttler matching vanilla `TickThrottler`.
/// Increments by `increment_step` (20) on each message/command and decrements
/// by 1 each server tick. Exceeding `threshold` (`20 * threshold_seconds`)
/// triggers `disconnect.spam` for non-operators.
#[derive(Debug, Clone, Copy)]
pub struct TickThrottler {
    increment_step: i32,
    threshold: i32,
    count: i32,
}

impl TickThrottler {
    #[inline]
    pub const fn new(increment_step: i32, threshold: i32) -> Self {
        Self { increment_step, threshold, count: 0 }
    }

    #[inline]
    pub fn tick(&mut self) {
        if self.count > 0 {
            self.count -= 1;
        }
    }

    /// Increments the counter and returns `true` if still strictly under threshold
    /// (or if throttling is disabled via `threshold <= 0`).
    #[inline]
    pub fn increment_and_check(&mut self) -> bool {
        if self.threshold <= 0 {
            return true;
        }
        self.count = self.count.saturating_add(self.increment_step);
        self.count < self.threshold
    }

    #[inline]
    pub fn count(&self) -> i32 {
        self.count
    }
}

// ---------------------------------------------------------------------------
// Vanilla Input (`net.minecraft.world.entity.player.Input`)
// ---------------------------------------------------------------------------

/// All 7 flags of `ServerboundPlayerInputPacket` (`Input.STREAM_CODEC`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlayerInput {
    pub forward: bool,
    pub backward: bool,
    pub left: bool,
    pub right: bool,
    pub jump: bool,
    pub shift: bool,
    pub sprint: bool,
}

impl PlayerInput {
    #[inline]
    pub const fn from_flags(flags: u8) -> Self {
        Self {
            forward: (flags & 0x01) != 0,
            backward: (flags & 0x02) != 0,
            left: (flags & 0x04) != 0,
            right: (flags & 0x08) != 0,
            jump: (flags & 0x10) != 0,
            shift: (flags & 0x20) != 0,
            sprint: (flags & 0x40) != 0,
        }
    }

    #[inline]
    pub const fn to_flags(self) -> u8 {
        (self.forward as u8)
            | ((self.backward as u8) << 1)
            | ((self.left as u8) << 2)
            | ((self.right as u8) << 3)
            | ((self.jump as u8) << 4)
            | ((self.shift as u8) << 5)
            | ((self.sprint as u8) << 6)
    }
}

/// Parsed `ServerboundChatPacket` (all fields of vanilla 26.3).
#[derive(Debug, Clone)]
pub struct ParsedChatPacket {
    pub message: String,
    pub timestamp_ms: i64,
    pub salt: i64,
    pub signature: Option<MessageSignature>,
    pub last_seen: LastSeenUpdate,
}

impl ParsedChatPacket {
    pub fn read(r: &mut Reader) -> Result<Self, ProtoError> {
        let message = r.string(256)?.to_string();
        if r.remaining() == 0 {
            // Minimal unsigned testbot payload compatibility when only string was written.
            return Ok(Self {
                message,
                timestamp_ms: now_epoch_millis(),
                salt: 0,
                signature: None,
                last_seen: LastSeenUpdate { offset: 0, acknowledged: 0, checksum: 0 },
            });
        }
        let timestamp_ms = r.i64()?;
        let salt = r.i64()?;
        let signature = if r.bool()? {
            let bytes = r.bytes(MESSAGE_SIGNATURE_BYTES)?;
            let mut arr = [0u8; MESSAGE_SIGNATURE_BYTES];
            arr.copy_from_slice(bytes);
            Some(MessageSignature(arr))
        } else {
            None
        };
        let last_seen = LastSeenUpdate::read(r)?;
        Ok(Self {
            message,
            timestamp_ms,
            salt,
            signature,
            last_seen,
        })
    }
}

/// Parsed `ServerboundChatCommandSignedPacket` (all fields of vanilla 26.3).
#[derive(Debug, Clone)]
pub struct ParsedSignedCommand {
    pub command: String,
    pub timestamp_ms: i64,
    pub salt: i64,
    pub argument_signatures: Vec<(String, MessageSignature)>,
    pub last_seen: LastSeenUpdate,
}

impl ParsedSignedCommand {
    pub fn read(r: &mut Reader) -> Result<Self, ProtoError> {
        let command = r.string(32767)?.to_string();
        if r.remaining() == 0 {
            return Ok(Self {
                command,
                timestamp_ms: now_epoch_millis(),
                salt: 0,
                argument_signatures: Vec::new(),
                last_seen: LastSeenUpdate { offset: 0, acknowledged: 0, checksum: 0 },
            });
        }
        let timestamp_ms = r.i64()?;
        let salt = r.i64()?;
        let arg_count = r.varint()?;
        if !(0..=8).contains(&arg_count) {
            return Err(ProtoError::Invalid("too many argument signatures"));
        }
        let mut argument_signatures = Vec::with_capacity(arg_count as usize);
        for _ in 0..arg_count {
            let name = r.string(16)?.to_string();
            let bytes = r.bytes(MESSAGE_SIGNATURE_BYTES)?;
            let mut arr = [0u8; MESSAGE_SIGNATURE_BYTES];
            arr.copy_from_slice(bytes);
            argument_signatures.push((name, MessageSignature(arr)));
        }
        let last_seen = LastSeenUpdate::read(r)?;
        Ok(Self {
            command,
            timestamp_ms,
            salt,
            argument_signatures,
            last_seen,
        })
    }
}

// ---------------------------------------------------------------------------
// PlaySession: unified play-phase protocol owner per Player
// ---------------------------------------------------------------------------

/// Unified play-phase protocol state for a single [`crate::game::player::Player`].
pub struct PlaySession {
    chat_spam: TickThrottler,
    cmd_spam: TickThrottler,
    cookies: CookieSession,
    initial_cookies: Vec<(String, Option<Vec<u8>>)>,
    channels: PluginChannels,
    pings: PingTracker,
    pending_packs: AHashMap<Uuid, bool>,
    pack_statuses: Vec<(Uuid, ResourcePackAction)>,
    active_dialog: bool,
    click_actions: Vec<(String, Option<Tag>)>,
    waiting_for_config: bool,
    last_seen: LastSeenValidator,
    sig_cache: MessageSignatureCache,
    chat_session: Option<RemoteChatSessionData>,
    chat_chain: Option<SignedMessageChainDecoder>,
    chat_validator: Option<SignedMessageValidator>,
    last_chat_ts_ms: i64,
    input: PlayerInput,
    boat_paddles: (bool, bool),
    debug_subscriptions: Vec<i32>,
    spectating_entity: Option<i32>,
    custom_chat_completions: Vec<String>,
    recipe_book_settings: RecipeBookSettings,
    highlighted_recipes: Vec<i32>,
    last_placed_recipe: Option<ParsedPlaceRecipe>,
    riding_jump_power: i32,
    riding_jumping: bool,
    mount_inventory_open_requests: u32,
    last_command_minecart: Option<ParsedSetCommandMinecart>,
    last_test_block: Option<ParsedSetTestBlock>,
    last_test_instance_action: Option<ParsedTestInstanceBlockAction>,
}

impl Default for PlaySession {
    fn default() -> Self {
        Self::new(10, 10, &[], &[], &[])
    }
}

impl PlaySession {
    pub fn new(
        chat_spam_seconds: i32,
        cmd_spam_seconds: i32,
        init_cookies: &[(String, Option<Vec<u8>>)],
        init_channels: &[String],
        init_payloads: &[(String, Vec<u8>)],
    ) -> Self {
        let mut channels = PluginChannels::default();
        if !init_channels.is_empty() {
            let refs: Vec<&str> = init_channels.iter().map(String::as_str).collect();
            channels.handle_register(&crate::net::session::encode_channel_list(&refs));
        }
        for (ch, data) in init_payloads {
            channels.record_payload(ch.clone(), data.clone());
        }
        Self {
            chat_spam: TickThrottler::new(20, chat_spam_seconds.saturating_mul(20)),
            cmd_spam: TickThrottler::new(20, cmd_spam_seconds.saturating_mul(20)),
            cookies: CookieSession::default(),
            initial_cookies: init_cookies.to_vec(),
            channels,
            pings: PingTracker::default(),
            pending_packs: AHashMap::new(),
            pack_statuses: Vec::new(),
            active_dialog: false,
            click_actions: Vec::new(),
            waiting_for_config: false,
            last_seen: LastSeenValidator::default(),
            sig_cache: MessageSignatureCache::default(),
            chat_session: None,
            chat_chain: None,
            chat_validator: None,
            last_chat_ts_ms: i64::MIN,
            input: PlayerInput::default(),
            boat_paddles: (false, false),
            debug_subscriptions: Vec::new(),
            spectating_entity: None,
            custom_chat_completions: Vec::new(),
            recipe_book_settings: RecipeBookSettings::default(),
            highlighted_recipes: Vec::new(),
            last_placed_recipe: None,
            riding_jump_power: 0,
            riding_jumping: false,
            mount_inventory_open_requests: 0,
            last_command_minecart: None,
            last_test_block: None,
            last_test_instance_action: None,
        }
    }

    /// Reconfigures spam thresholds from server `Config` after construction.
    pub fn configure_spam(&mut self, chat_spam_seconds: i32, cmd_spam_seconds: i32) {
        self.chat_spam = TickThrottler::new(20, chat_spam_seconds.saturating_mul(20));
        self.cmd_spam = TickThrottler::new(20, cmd_spam_seconds.saturating_mul(20));
    }

    /// Per-tick decay (hot path: 2 integer comparisons, 0 allocations).
    #[inline]
    pub fn tick(&mut self) {
        self.chat_spam.tick();
        self.cmd_spam.tick();
    }

    /// Returns `true` if the player exceeded chat spam limits and should be kicked (`disconnect.spam`).
    #[inline]
    pub fn check_chat_spam(&mut self, is_op: bool) -> bool {
        !self.chat_spam.increment_and_check() && !is_op
    }

    /// Returns `true` if the player exceeded command spam limits and should be kicked (`disconnect.spam`).
    #[inline]
    pub fn check_cmd_spam(&mut self, is_op: bool) -> bool {
        !self.cmd_spam.increment_and_check() && !is_op
    }

    // ---- Cookies ----

    pub fn request_cookie(&mut self, key: impl Into<String>) -> BytesMut {
        let k = key.into();
        let pkt = out::cookie_request(&k);
        self.cookies.request(k);
        pkt
    }

    pub fn store_cookie(key: &str, payload: &[u8]) -> BytesMut {
        out::store_cookie(key, payload)
    }

    /// Handles `play/S cookie_response`. Returns `false` if unsolicited (caller must kick).
    pub fn on_cookie_response(&mut self, key: &str, payload: Option<Vec<u8>>) -> bool {
        if self.cookies.handle_response(key, payload.clone()) {
            self.initial_cookies.push((key.to_string(), payload));
            true
        } else {
            false
        }
    }

    pub fn cookies(&self) -> &[(String, Option<Vec<u8>>)] {
        &self.initial_cookies
    }

    // ---- Plugin channels (`custom_payload`) ----

    /// Handles `play/S custom_payload`. Returns `Some(brand)` when `minecraft:brand` updates.
    pub fn on_custom_payload(&mut self, channel: &str, data: &[u8]) -> Option<String> {
        match channel {
            "minecraft:brand" => Reader::new(data).string(256).ok().map(ToString::to_string),
            "minecraft:register" => {
                self.channels.handle_register(data);
                None
            }
            "minecraft:unregister" => {
                self.channels.handle_unregister(data);
                None
            }
            _ => {
                self.channels.record_payload(channel.to_string(), data.to_vec());
                None
            }
        }
    }

    pub fn send_custom_payload(channel: &str, data: &[u8]) -> BytesMut {
        out::custom_payload(channel, data)
    }

    pub fn registered_channels(&self) -> &[String] {
        self.channels.registered()
    }

    pub fn received_payloads(&self) -> &[(String, Vec<u8>)] {
        self.channels.payloads()
    }

    // ---- Ping / Pong ----

    pub fn send_ping(&mut self, id: i32, now: Instant) -> BytesMut {
        self.pings.record_sent(id, now);
        out::ping(id)
    }

    pub fn on_pong(&mut self, id: i32) -> bool {
        self.pings.on_pong(id)
    }

    pub fn acked_pings(&self) -> &[i32] {
        self.pings.acked_ids()
    }

    // ---- Resource packs in Play ----

    pub fn push_resource_pack(
        &mut self,
        id: Uuid,
        url: &str,
        hash: &str,
        required: bool,
        prompt: Option<&Text>,
    ) -> BytesMut {
        self.pending_packs.insert(id, required);
        out::resource_pack_push(id, url, hash, required, prompt)
    }

    pub fn pop_resource_pack(&mut self, id: Option<Uuid>) -> BytesMut {
        match id {
            Some(u) => {
                self.pending_packs.remove(&u);
            }
            None => self.pending_packs.clear(),
        }
        out::resource_pack_pop(id)
    }

    /// Handles `play/S resource_pack`. Returns `true` when the player must be kicked
    /// with `multiplayer.requiredTexturePrompt.disconnect`.
    pub fn on_resource_pack(&mut self, id: Uuid, action: ResourcePackAction, server_required: bool) -> bool {
        let pack_required = if action.is_terminal() {
            self.pending_packs.remove(&id).unwrap_or(server_required)
        } else {
            self.pending_packs.get(&id).copied().unwrap_or(server_required)
        };
        self.pack_statuses.push((id, action));
        action == ResourcePackAction::Declined && pack_required
    }

    pub fn pack_statuses(&self) -> &[(Uuid, ResourcePackAction)] {
        &self.pack_statuses
    }

    // ---- Dialogs & Custom Click Action ----

    pub fn show_dialog_inline(&mut self, dialog: &Tag) -> BytesMut {
        self.active_dialog = true;
        out::show_dialog_inline(dialog)
    }

    pub fn clear_dialog(&mut self) -> BytesMut {
        self.active_dialog = false;
        out::clear_dialog()
    }

    #[inline]
    pub fn has_active_dialog(&self) -> bool {
        self.active_dialog
    }

    pub fn on_custom_click_action(&mut self, id: String, payload: Option<Tag>) {
        self.active_dialog = false;
        self.click_actions.push((id, payload));
    }

    pub fn click_actions(&self) -> &[(String, Option<Tag>)] {
        &self.click_actions
    }

    // ---- Reconfiguration ----

    pub fn begin_reconfigure(&mut self) -> BytesMut {
        self.waiting_for_config = true;
        self.active_dialog = false;
        out::start_configuration()
    }

    pub fn on_configuration_acknowledged(&mut self) -> Result<(), &'static str> {
        if !self.waiting_for_config {
            return Err("Client acknowledged config, but none was requested");
        }
        self.waiting_for_config = false;
        Ok(())
    }

    #[inline]
    pub fn is_waiting_for_config(&self) -> bool {
        self.waiting_for_config
    }

    // ---- Chat session, LastSeen, DeleteChat, CustomChatCompletions ----

    pub fn last_seen_mut(&mut self) -> &mut LastSeenValidator {
        &mut self.last_seen
    }

    pub fn sig_cache_mut(&mut self) -> &mut MessageSignatureCache {
        &mut self.sig_cache
    }

    /// Validates `S_CHAT_ACK` offset.
    pub fn on_chat_ack(&mut self, offset: i32) -> Result<(), &'static str> {
        self.last_seen.apply_offset(offset)
    }

    /// Validates `S_CHAT` / `S_CHAT_COMMAND_SIGNED` timestamp order and `LastSeenMessages.Update`.
    pub fn validate_chat_message(
        &mut self,
        timestamp_ms: i64,
        signature: Option<&MessageSignature>,
        update: LastSeenUpdate,
    ) -> Result<Vec<MessageSignature>, &'static str> {
        if timestamp_ms < self.last_chat_ts_ms {
            return Err("out-of-order chat message");
        }
        self.last_chat_ts_ms = timestamp_ms;
        let entries = self.last_seen.apply_update(update)?;
        self.sig_cache.push(&entries, signature);
        Ok(entries)
    }

    /// Builds `ClientboundDeleteChatPacket` using `MessageSignatureCache` packing.
    pub fn build_delete_chat(&self, sig: &MessageSignature) -> BytesMut {
        match self.sig_cache.pack(sig) {
            Some(packed_id) => out::delete_chat_packed(packed_id),
            None => out::delete_chat_full(&sig.0),
        }
    }

    /// Validates and installs a `RemoteChatSessionData` (`handleChatSessionUpdate`).
    /// Returns `Err(disconnect_key)` on expired/regressed/malformed key.
    pub fn on_chat_session_update(&mut self, data: RemoteChatSessionData) -> Result<(), &'static str> {
        self.on_chat_session_update_for(Uuid::nil(), data, &[])
    }

    /// Full Vanilla `handleChatSessionUpdate` with profile UUID & optional trusted Mojang root keys.
    pub fn on_chat_session_update_for(
        &mut self,
        profile_id: Uuid,
        data: RemoteChatSessionData,
        trusted_root_keys_der: &[&[u8]],
    ) -> Result<(), &'static str> {
        if let Some(old) = &self.chat_session {
            if old.expires_at_ms == data.expires_at_ms
                && old.public_key_der == data.public_key_der
                && old.key_signature == data.key_signature
            {
                return Ok(());
            }
            if data.expires_at_ms < old.expires_at_ms {
                return Err("multiplayer.disconnect.expired_public_key");
            }
        }
        let now_ms = now_epoch_millis();
        let ppk = ProfilePublicKey::create_validated(profile_id, data.clone(), trusted_root_keys_der, now_ms)?;
        if data.is_expired_at(now_ms) {
            return Err("multiplayer.disconnect.expired_public_key");
        }
        self.chat_chain = Some(SignedMessageChainDecoder::signed(profile_id, ppk.clone()));
        self.chat_validator = Some(SignedMessageValidator::key_based(ppk));
        self.chat_session = Some(data);
        Ok(())
    }

    /// Validates `S_CHAT` `LastSeenMessages` + cryptographic `SignedMessageChain` / `SignedMessageValidator`.
    pub fn unpack_and_validate_chat(
        &mut self,
        sender: Uuid,
        parsed: &ParsedChatPacket,
        enforce_secure_profile: bool,
    ) -> Result<VerifiedChatMessage, ChatDecodeError> {
        let last_seen = self
            .validate_chat_message(parsed.timestamp_ms, parsed.signature.as_ref(), parsed.last_seen)
            .map_err(|_| ChatDecodeError::OutOfOrderChat)?;
        let body = SignedMessageBody {
            content: parsed.message.clone(),
            timestamp_ms: parsed.timestamp_ms,
            salt: parsed.salt,
            last_seen,
        };
        let now_ms = now_epoch_millis();
        let chain = self
            .chat_chain
            .get_or_insert_with(|| SignedMessageChainDecoder::unsigned(sender));
        let msg = chain.unpack(parsed.signature.clone(), body, enforce_secure_profile, now_ms)?;
        if let Some(val) = &mut self.chat_validator {
            val.update_and_validate(msg, now_ms)
                .ok_or(ChatDecodeError::InvalidSignature)
        } else {
            Ok(msg)
        }
    }

    /// Formats a `ClientboundPlayerChatPacket` (`play::C_PLAYER_CHAT`, id 66) for this viewer,
    /// recording the message signature into this viewer's `LastSeenValidator` and `MessageSignatureCache`.
    pub fn format_player_chat_for_viewer(
        &mut self,
        global_index: i32,
        msg: &VerifiedChatMessage,
        viewer_text_filtering: bool,
        sender_display_name: &Text,
    ) -> BytesMut {
        let pkt = build_player_chat_packet(
            global_index,
            msg,
            &self.sig_cache,
            viewer_text_filtering,
            CHAT_TYPE_CHAT,
            sender_display_name,
            None,
        );
        if let Some(sig) = &msg.signature {
            self.last_seen.add_pending(sig.clone());
            self.sig_cache.push(&msg.body.last_seen, Some(sig));
        }
        pkt
    }

    /// Returns this player's named Vanilla 26.3 [`PermissionSet`].
    #[inline]
    pub fn permissions(&self, op_level: u8, chat_mode: i32) -> PermissionSet {
        PermissionSet::for_player(op_level, chat_mode)
    }

    pub fn chat_session(&self) -> Option<&RemoteChatSessionData> {
        self.chat_session.as_ref()
    }

    pub fn apply_custom_chat_completions(&mut self, action: out::ChatCompletionAction, entries: &[&str]) -> BytesMut {
        match action {
            out::ChatCompletionAction::Add => {
                for &e in entries {
                    if !self.custom_chat_completions.iter().any(|x| x == e) {
                        self.custom_chat_completions.push(e.to_string());
                    }
                }
            }
            out::ChatCompletionAction::Remove => {
                self.custom_chat_completions.retain(|x| !entries.iter().any(|e| e == x));
            }
            out::ChatCompletionAction::Set => {
                self.custom_chat_completions = entries.iter().map(|s| (*s).to_string()).collect();
            }
        }
        out::custom_chat_completions(action, entries)
    }

    // ---- PlayerInput, Boat paddles, Debug subscriptions, Spectator camera ----

    /// Decodes `ServerboundPlayerInputPacket` flags, records full 7-bit [`PlayerInput`],
    /// and returns `(new_input, shift_changed)`.
    #[inline]
    pub fn on_player_input(&mut self, flags: u8) -> (PlayerInput, bool) {
        let next = PlayerInput::from_flags(flags);
        let shift_changed = next.shift != self.input.shift;
        self.input = next;
        (next, shift_changed)
    }

    #[inline]
    pub fn input(&self) -> PlayerInput {
        self.input
    }

    /// Updates `ServerboundPaddleBoatPacket` state and returns whether either paddle changed.
    #[inline]
    pub fn on_boat_paddles(&mut self, left: bool, right: bool) -> bool {
        let next = (left, right);
        let changed = self.boat_paddles != next;
        self.boat_paddles = next;
        changed
    }

    #[inline]
    pub fn boat_paddles(&self) -> (bool, bool) {
        self.boat_paddles
    }

    /// Decodes `ServerboundDebugSubscriptionRequestPacket` (`0..=32` registry IDs)
    /// and replaces the active debug subscription set.
    pub fn on_debug_subscription_request(&mut self, r: &mut Reader) -> Result<(), ProtoError> {
        let count = r.varint()?;
        if !(0..=32).contains(&count) {
            return Err(ProtoError::Invalid("too many debug subscriptions"));
        }
        self.debug_subscriptions.clear();
        for _ in 0..count {
            let id = r.varint()?;
            if !self.debug_subscriptions.contains(&id) {
                self.debug_subscriptions.push(id);
            }
        }
        Ok(())
    }

    pub fn debug_subscriptions(&self) -> &[i32] {
        &self.debug_subscriptions
    }

    /// Updates spectator camera target and returns the corresponding `ClientboundSetCameraPacket`.
    pub fn apply_spectator_camera(&mut self, target_eid: Option<i32>, self_eid: i32) -> BytesMut {
        self.spectating_entity = target_eid;
        out::set_camera(target_eid.unwrap_or(self_eid))
    }

    #[inline]
    pub fn spectating_entity(&self) -> Option<i32> {
        self.spectating_entity
    }

    // ---- Recipe book (`S_PLACE_RECIPE`, `S_RECIPE_BOOK_CHANGE_SETTINGS`, `S_RECIPE_BOOK_SEEN_RECIPE`) ----

    pub fn on_place_recipe(&mut self, pkt: ParsedPlaceRecipe) {
        self.highlighted_recipes.retain(|&id| id != pkt.recipe_display_id);
        self.last_placed_recipe = Some(pkt);
    }

    pub fn last_placed_recipe(&self) -> Option<ParsedPlaceRecipe> {
        self.last_placed_recipe
    }

    pub fn on_recipe_book_change_settings(&mut self, pkt: ParsedRecipeBookChangeSettings) {
        self.recipe_book_settings
            .set(pkt.book_type, pkt.is_open, pkt.is_filtering);
    }

    #[inline]
    pub fn recipe_book_settings(&self) -> RecipeBookSettings {
        self.recipe_book_settings
    }

    pub fn recipe_book_settings_packet(&self) -> BytesMut {
        crate::net::packets::recipe_book_settings_packet(&self.recipe_book_settings)
    }

    pub fn mark_recipe_highlighted(&mut self, display_id: i32) {
        if !self.highlighted_recipes.contains(&display_id) {
            self.highlighted_recipes.push(display_id);
        }
    }

    pub fn on_recipe_book_seen_recipe(&mut self, pkt: ParsedRecipeBookSeenRecipe) -> bool {
        let before = self.highlighted_recipes.len();
        self.highlighted_recipes.retain(|&id| id != pkt.recipe_display_id);
        self.highlighted_recipes.len() != before
    }

    pub fn is_recipe_highlighted(&self, display_id: i32) -> bool {
        self.highlighted_recipes.contains(&display_id)
    }

    // ---- Mount riding jump & open mount inventory (`S_PLAYER_COMMAND` actions 3, 4, 5) ----

    #[inline]
    pub fn on_riding_jump_start(&mut self, power: i32) {
        if power > 0 {
            self.riding_jump_power = power.clamp(0, 100);
            self.riding_jumping = true;
        }
    }

    #[inline]
    pub fn on_riding_jump_stop(&mut self) {
        self.riding_jumping = false;
    }

    #[inline]
    pub fn riding_jump_power(&self) -> i32 {
        self.riding_jump_power
    }

    #[inline]
    pub fn is_riding_jumping(&self) -> bool {
        self.riding_jumping
    }

    #[inline]
    pub fn on_open_mount_inventory(&mut self) {
        self.mount_inventory_open_requests = self.mount_inventory_open_requests.saturating_add(1);
    }

    #[inline]
    pub fn take_mount_inventory_request(&mut self) -> bool {
        if self.mount_inventory_open_requests > 0 {
            self.mount_inventory_open_requests -= 1;
            true
        } else {
            false
        }
    }

    // ---- Command minecart & GameTest block packets (`S_SET_COMMAND_MINECART`, `S_SET_TEST_BLOCK`, `S_TEST_INSTANCE_BLOCK_ACTION`) ----

    /// Vanilla `ServerGamePacketListenerImpl.handleSetCommandMinecart`:
    /// enforces `canUseGameMasterBlocks()` and returns the exact feedback component.
    pub fn on_set_command_minecart(
        &mut self,
        pkt: ParsedSetCommandMinecart,
        can_use_gm_blocks: bool,
        command_blocks_enabled: bool,
    ) -> Option<Text> {
        if !can_use_gm_blocks {
            return Some(Text::key("advMode.notAllowed"));
        }
        let cmd = pkt.command.clone();
        self.last_command_minecart = Some(pkt);
        if cmd.is_empty() {
            None
        } else {
            let key = if command_blocks_enabled {
                "advMode.setCommand.success"
            } else {
                "advMode.setCommand.disabled"
            };
            Some(Text::tr(key, vec![Text::plain(cmd)]))
        }
    }

    pub fn last_command_minecart(&self) -> Option<&ParsedSetCommandMinecart> {
        self.last_command_minecart.as_ref()
    }

    /// Vanilla `ServerGamePacketListenerImpl.handleSetTestBlock`.
    pub fn on_set_test_block(&mut self, pkt: ParsedSetTestBlock, can_use_gm_blocks: bool) -> bool {
        if !can_use_gm_blocks {
            return false;
        }
        self.last_test_block = Some(pkt);
        true
    }

    pub fn last_test_block(&self) -> Option<&ParsedSetTestBlock> {
        self.last_test_block.as_ref()
    }

    /// Vanilla `ServerGamePacketListenerImpl.handleTestInstanceBlockAction`.
    /// Returns a `ClientboundTestInstanceBlockStatus` response on `Query`.
    pub fn on_test_instance_block_action(
        &mut self,
        pkt: ParsedTestInstanceBlockAction,
        can_use_gm_blocks: bool,
    ) -> Option<BytesMut> {
        if !can_use_gm_blocks {
            return None;
        }
        let reply = if pkt.action == TestInstanceBlockAction::Query {
            let status_text = match &pkt.data.test {
                Some(name) => Text::tr("test_instance_block.description", vec![Text::plain(name.clone())]),
                None => Text::key("test_instance_block.invalid_test"),
            };
            Some(out::test_instance_block_status(&status_text, Some(pkt.data.size)))
        } else {
            None
        };
        self.last_test_instance_action = Some(pkt);
        reply
    }

    pub fn last_test_instance_action(&self) -> Option<&ParsedTestInstanceBlockAction> {
        self.last_test_instance_action.as_ref()
    }
}

#[inline]
fn now_epoch_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sig(seed: u8) -> MessageSignature {
        let mut b = [0u8; MESSAGE_SIGNATURE_BYTES];
        for (i, slot) in b.iter_mut().enumerate() {
            *slot = seed.wrapping_add(i as u8);
        }
        MessageSignature(b)
    }

    #[test]
    fn tick_throttler_enforces_chat_and_command_spam_for_non_ops() {
        // 10s threshold => 200 ticks, step 20 => 9 messages under threshold, 10th kicks.
        let mut ps = PlaySession::new(10, 10, &[], &[], &[]);
        for _ in 0..9 {
            assert!(!ps.check_chat_spam(false));
        }
        assert!(ps.check_chat_spam(false), "10th rapid chat must trigger disconnect.spam");
        // Operators bypass spam kick (matching vanilla ServerGamePacketListenerImpl.detectRateSpam).
        assert!(!ps.check_chat_spam(true));

        // After decaying for 20 ticks, count drops by 20.
        let before = ps.chat_spam.count();
        for _ in 0..20 {
            ps.tick();
        }
        assert_eq!(ps.chat_spam.count(), before - 20);
    }

    #[test]
    fn last_seen_validator_offset_checksum_and_signature_cache_match_vanilla() {
        let mut val = LastSeenValidator::default();
        let s1 = sig(1);
        let s2 = sig(2);
        val.add_pending(s1.clone());
        val.add_pending(s2.clone());
        assert_eq!(val.tracked_count(), 22);

        // Invalid offset (> 2) fails
        assert!(val.apply_offset(3).is_err());
        assert!(val.apply_offset(-1).is_err());

        // Advance by 2: window now holds 18 nulls followed by [s1, s2] at indices 18 and 19.
        let mut sum: i32 = 1;
        sum = sum.wrapping_mul(31).wrapping_add(s1.checksum());
        sum = sum.wrapping_mul(31).wrapping_add(s2.checksum());
        let expected_chk = if (sum as i8) == 0 { 1 } else { sum as i8 };

        let ack_mask = (1u32 << 18) | (1u32 << 19);
        // Wrong checksum rejected
        let bad_chk = expected_chk.wrapping_add(1).max(1);
        let mut val_bad = LastSeenValidator::default();
        val_bad.add_pending(s1.clone());
        val_bad.add_pending(s2.clone());
        assert!(val_bad
            .apply_update(LastSeenUpdate { offset: 2, acknowledged: ack_mask, checksum: bad_chk })
            .is_err());

        // Valid update succeeds
        let seen = val
            .apply_update(LastSeenUpdate { offset: 2, acknowledged: ack_mask, checksum: expected_chk })
            .expect("valid last seen update");
        assert_eq!(seen, vec![s1.clone(), s2.clone()]);

        // MessageSignatureCache packs & unpacks pushed signatures
        let mut cache = MessageSignatureCache::default();
        cache.push(&seen, None);
        let id_s2 = cache.pack(&s2).expect("s2 cached");
        let id_s1 = cache.pack(&s1).expect("s1 cached");
        assert_eq!(id_s2, 0);
        assert_eq!(id_s1, 1);
        assert_eq!(cache.unpack(id_s2), Some(&s2));
        assert_eq!(cache.unpack(id_s1), Some(&s1));
    }

    #[test]
    fn player_input_roundtrips_all_seven_bits() {
        let inp = PlayerInput {
            forward: true,
            backward: false,
            left: true,
            right: false,
            jump: true,
            shift: true,
            sprint: true,
        };
        let bits = inp.to_flags();
        assert_eq!(bits, 0x01 | 0x04 | 0x10 | 0x20 | 0x40);
        assert_eq!(PlayerInput::from_flags(bits), inp);
    }

    #[test]
    fn play_session_cookies_channels_pings_packs_and_reconfig() {
        let mut ps = PlaySession::default();
        // Cookies
        let _ = ps.request_cookie("rinesrv:play_tok");
        assert!(!ps.on_cookie_response("rinesrv:unsolicited", None));
        assert!(ps.on_cookie_response("rinesrv:play_tok", Some(b"ok".to_vec())));
        assert_eq!(ps.cookies(), &[("rinesrv:play_tok".into(), Some(b"ok".to_vec()))]);

        // Plugin channels
        assert_eq!(ps.on_custom_payload("minecraft:register", b"mod:a\0mod:b"), None);
        assert_eq!(ps.registered_channels(), &["mod:a", "mod:b"]);
        assert_eq!(ps.on_custom_payload("minecraft:unregister", b"mod:a"), None);
        assert_eq!(ps.registered_channels(), &["mod:b"]);
        assert_eq!(ps.on_custom_payload("mod:b", b"hello"), None);
        assert_eq!(ps.received_payloads(), &[("mod:b".into(), b"hello".to_vec())]);

        // Pings
        let _ = ps.send_ping(77, Instant::now());
        assert!(!ps.on_pong(99));
        assert!(ps.on_pong(77));
        assert_eq!(ps.acked_pings(), &[77]);

        // Resource pack in Play: required decline -> kick
        let pack_id = Uuid::new_v4();
        let _ = ps.push_resource_pack(pack_id, "https://example.com/p.zip", "", true, None);
        assert!(!ps.on_resource_pack(pack_id, ResourcePackAction::Accepted, false));
        assert!(ps.on_resource_pack(pack_id, ResourcePackAction::Declined, false));

        // Reconfigure: ack before request fails; ack after request succeeds
        assert!(ps.on_configuration_acknowledged().is_err());
        let _ = ps.begin_reconfigure();
        assert!(ps.is_waiting_for_config());
        assert!(ps.on_configuration_acknowledged().is_ok());
        assert!(!ps.is_waiting_for_config());
    }

    #[test]
    fn play_session_handles_recipe_book_riding_jump_mount_inv_and_test_blocks() {
        let mut ps = PlaySession::default();

        // Recipe book settings + seen + place
        ps.on_recipe_book_change_settings(ParsedRecipeBookChangeSettings {
            book_type: RecipeBookType::Furnace,
            is_open: true,
            is_filtering: true,
        });
        assert!(ps.recipe_book_settings().is_open(RecipeBookType::Furnace));
        assert!(ps.recipe_book_settings().is_filtering(RecipeBookType::Furnace));
        ps.mark_recipe_highlighted(12);
        assert!(ps.is_recipe_highlighted(12));
        assert!(ps.on_recipe_book_seen_recipe(ParsedRecipeBookSeenRecipe { recipe_display_id: 12 }));
        assert!(!ps.is_recipe_highlighted(12));
        ps.on_place_recipe(ParsedPlaceRecipe { container_id: 1, recipe_display_id: 12, use_max_items: true });
        assert_eq!(ps.last_placed_recipe().unwrap().recipe_display_id, 12);

        // Riding jump & mount inventory
        ps.on_riding_jump_start(150);
        assert!(ps.is_riding_jumping());
        assert_eq!(ps.riding_jump_power(), 100); // clamped 0..=100
        ps.on_riding_jump_stop();
        assert!(!ps.is_riding_jumping());
        ps.on_open_mount_inventory();
        assert!(ps.take_mount_inventory_request());
        assert!(!ps.take_mount_inventory_request());

        // Set command minecart permissions & feedback
        let pkt = ParsedSetCommandMinecart { entity_id: 5, command: "say hi".into(), track_output: true };
        let denied = ps.on_set_command_minecart(pkt.clone(), false, true);
        assert!(denied.is_some());
        assert!(ps.last_command_minecart().is_none());
        let ok = ps.on_set_command_minecart(pkt, true, true);
        assert!(ok.is_some());
        assert_eq!(ps.last_command_minecart().unwrap().command, "say hi");

        // Set test block & test instance block query reply
        assert!(!ps.on_set_test_block(
            ParsedSetTestBlock {
                position: rine_protocol::BlockPos::new(0, 64, 0),
                mode: crate::net::packets::TestBlockMode::Start,
                message: "m".into(),
            },
            false,
        ));
        assert!(ps.on_set_test_block(
            ParsedSetTestBlock {
                position: rine_protocol::BlockPos::new(0, 64, 0),
                mode: crate::net::packets::TestBlockMode::Start,
                message: "m".into(),
            },
            true,
        ));
        let reply = ps.on_test_instance_block_action(
            ParsedTestInstanceBlockAction {
                pos: rine_protocol::BlockPos::new(1, 64, 1),
                action: TestInstanceBlockAction::Query,
                data: crate::net::packets::TestInstanceBlockData {
                    test: Some("minecraft:always_pass".into()),
                    size: [3, 3, 3],
                    rotation: 0,
                    ignore_entities: false,
                    status: crate::net::packets::TestInstanceStatus::Cleared,
                    error_message: None,
                },
            },
            true,
        );
        assert!(reply.is_some());
    }
}
