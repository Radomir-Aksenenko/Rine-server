//! End-to-end test: starts a real JDK 25 JVM with official Paper 26.3 API (`paper-api-26.3.jar`
//! + Adventure/MiniMessage/SnakeYAML/Guava/Gson) and loads BOTH `hello.jar` and `paper-demo.jar`
//! simultaneously (testing multi-plugin loading, NativeBridge JNI callbacks, ServicesManager,
//! YamlConfiguration, MiniMessage, BukkitScheduler, Commands, and real Paper HandlerList sync hooks).

use std::path::Path;
use std::time::{Duration, Instant};

use std::sync::Arc;
use rine_plugin::{
    Action, CommandSender, Event, MobGoalOp, NmsWorldCallbacks, PacketDirection,
    PacketInterceptResult, PluginHost, Query, QueryResult, SyncKind,
};

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = chunk.get(1).copied().unwrap_or(0) as usize;
        let b2 = chunk.get(2).copied().unwrap_or(0) as usize;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[(triple >> 18) & 0x3F] as char);
        out.push(TABLE[(triple >> 12) & 0x3F] as char);
        out.push(if chunk.len() > 1 { TABLE[(triple >> 6) & 0x3F] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[triple & 0x3F] as char } else { '=' });
    }
    out
}

fn encode_varint(mut v: i32, out: &mut Vec<u8>) {
    loop {
        let mut b = (v & 0x7F) as u8;
        v = ((v as u32) >> 7) as i32;
        if v != 0 {
            b |= 0x80;
        }
        out.push(b);
        if v == 0 {
            break;
        }
    }
}

fn encode_move_pos(x: f64, y: f64, z: f64, flags: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(26);
    encode_varint(30, &mut out); // S_MOVE_PLAYER_POS = 30
    out.extend_from_slice(&x.to_be_bytes());
    out.extend_from_slice(&y.to_be_bytes());
    out.extend_from_slice(&z.to_be_bytes());
    out.push(flags);
    out
}

fn wait_for_actions(
    host: &PluginHost,
    timeout: Duration,
    ready: impl Fn(&[Action]) -> bool,
) -> Vec<Action> {
    let deadline = Instant::now() + timeout;
    let mut out = Vec::new();
    loop {
        out.extend(host.tick());
        if ready(&out) || Instant::now() >= deadline {
            return out;
        }
        host.post(Event::ServerTick { tick: 0 });
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn paper_26_3_and_hello_plugins_end_to_end() {
    let hello_jar = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugin-api/examples/hello.jar");
    let demo_jar = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugin-api/examples/paper-demo.jar");
    let nms_jar = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugin-api/examples/nms-demo.jar");
    let modern_jar = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugin-api/examples/modern-paper-demo.jar");
    let legacy_jar = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugin-api/examples/legacy-nms-demo.jar");
    assert!(hello_jar.is_file(), "missing {} - run plugin-api/build.ps1 first", hello_jar.display());
    assert!(demo_jar.is_file(), "missing {} - run plugin-api/build.ps1 first", demo_jar.display());
    assert!(nms_jar.is_file(), "missing {} - run plugin-api/build.ps1 first", nms_jar.display());
    assert!(modern_jar.is_file(), "missing {} - run plugin-api/build.ps1 first", modern_jar.display());
    assert!(legacy_jar.is_file(), "missing {} - run plugin-api/build.ps1 first", legacy_jar.display());

    let dir = std::env::temp_dir().join(format!("rine-plugin-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    std::fs::copy(&hello_jar, dir.join("hello.jar")).expect("copy hello.jar");
    std::fs::copy(&demo_jar, dir.join("paper-demo.jar")).expect("copy paper-demo.jar");
    std::fs::copy(&nms_jar, dir.join("nms-demo.jar")).expect("copy nms-demo.jar");
    std::fs::copy(&modern_jar, dir.join("modern-paper-demo.jar")).expect("copy modern-paper-demo.jar");
    std::fs::copy(&legacy_jar, dir.join("legacy-nms-demo.jar")).expect("copy legacy-nms-demo.jar");

    let host = match PluginHost::start(&dir) {
        Ok(Some(host)) => host,
        Ok(None) => {
            eprintln!("SKIP: no JVM found (set JAVA_HOME to a JDK); jvm test not run");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        Err(e) => panic!("PluginHost::start failed: {e:?}"),
    };

    // Allow extra scheduling headroom under parallel CI/build CPU contention.
    host.set_sync_timeout(Duration::from_millis(500));

    // Attach synchronous NativeBridge query handler & block state codec
    host.set_query_handler(|q| match q {
        Query::BlockAt { x: 0, y: 64, z: 0, .. } => QueryResult::Block {
            state: "minecraft:emerald_block".into(),
        },
        Query::BiomeAt { dim, .. } => QueryResult::Biome {
            name: match dim.as_str() {
                "minecraft:the_nether" => "minecraft:nether_wastes".into(),
                "minecraft:the_end" => "minecraft:the_end".into(),
                _ => "minecraft:plains".into(),
            },
        },
        _ => QueryResult::NotFound,
    });
    host.set_nms_world_callbacks(NmsWorldCallbacks {
        biome_reader: Some(Arc::new(|_, _, _, _| Some([3u8; 64]))),
        light_reader: Some(Arc::new(|_, _, _, _, _| Some(vec![0x55u8; 2048]))),
        heightmap_reader: Some(Arc::new(|_, _, _, _| Some([70i32; 256]))),
        loaded_chunks_reader: Some(Arc::new(|_| vec![0i64])),
        biome_resolver: Some(Arc::new(|k| match k {
            "minecraft:desert" => Some(5),
            _ => Some(0),
        })),
        biome_namer: Some(Arc::new(|id| match id {
            5 => Some("minecraft:desert".into()),
            _ => Some("minecraft:plains".into()),
        })),
    });
    host.set_block_state_codec(
        |spec| match spec {
            "minecraft:air" => Some(0),
            "minecraft:diamond_block" => Some(57),
            _ => Some(1),
        },
        |id| match id {
            0 => Some("minecraft:air".into()),
            57 => Some("minecraft:diamond_block".into()),
            _ => Some("minecraft:stone".into()),
        },
    );
    // Before any player joins, no Netty handler is injected -> zero-overhead fast path!
    assert!(!host.wants_inbound_packets());
    assert!(!host.wants_outbound_packets());

    // 1. PlayerLoginEvent -> JoinRich: preserves the same Player / CraftHumanEntity.perm across login -> join;
    //    hello.jar emits Broadcast; paper-demo.jar emits MiniMessage + YamlConfiguration BroadcastComponent;
    //    modern-paper-demo.jar checks CraftHumanEntity.perm reflection, hasPermission(null), and Window 0 slots!
    assert!(host.wants_sync(SyncKind::PlayerLogin));
    assert!(!host.sync_cancel(&Event::PlayerLogin {
        name: "Tester".into(),
        uuid: "00000000-0000-0000-0000-000000000001".into(),
        hostname: "localhost".into(),
        address: "127.0.0.1".into(),
    }));
    host.post(Event::JoinRich {
        name: "Tester".into(),
        uuid: "00000000-0000-0000-0000-000000000001".into(),
        addr: "127.0.0.1:25560".into(),
        locale: "ru_ru".into(),
        brand: "fabric".into(),
    });
    let actions = wait_for_actions(&host, Duration::from_secs(5), |a| {
        a.iter().any(|x| matches!(x, Action::Broadcast(_)))
            && a.iter().any(|x| matches!(x, Action::BroadcastComponent { .. }))
    });
    assert!(
        actions.iter().any(|a| matches!(a, Action::Broadcast(t) if t.contains("Tester"))),
        "expected hello.jar Broadcast containing Tester, got {actions:?}"
    );
    assert!(
        actions.iter().any(|a| matches!(
            a,
            Action::BroadcastComponent { text_json }
                if text_json.contains("Welcome from Paper 26.3 YamlConfiguration!")
                && text_json.contains("Tester")
        )),
        "expected paper-demo.jar Adventure BroadcastComponent, got {actions:?}"
    );

    // 2. Command /hello -> hello.jar replies
    host.post(Event::Command {
        name: "Tester".into(),
        line: "/hello".into(),
    });
    let actions = wait_for_actions(&host, Duration::from_secs(5), |a| {
        a.iter().any(|x| matches!(x, Action::Message { .. }))
    });
    assert!(
        actions.iter().any(|a| matches!(
            a,
            Action::Message { player, text } if player == "Tester" && text.contains("Привет")
        )),
        "expected hello.jar Message reply to /hello, got {actions:?}"
    );

    // 3. Command /demo -> ServicesManager (DemoEconomy=500) + NativeBridge.querySync (EMERALD_BLOCK) + BukkitScheduler!
    host.post(Event::Command {
        name: "Tester".into(),
        line: "/demo".into(),
    });
    let actions = wait_for_actions(&host, Duration::from_secs(5), |a| {
        a.iter().any(|x| matches!(x, Action::MessageComponent { .. }))
            && a.iter().any(|x| matches!(x, Action::BroadcastComponent { .. }))
    });
    assert!(
        actions.iter().any(|a| matches!(
            a,
            Action::MessageComponent { player, text_json }
                if player == "Tester"
                && text_json.contains("Balance=500")
                && text_json.contains("Block=EMERALD_BLOCK")
                && text_json.contains("API5B=true")
        )),
        "expected paper-demo.jar MessageComponent with ServicesManager+NativeBridge+5B Core API result, got {actions:?}"
    );
    assert!(
        actions.iter().any(|a| matches!(
            a,
            Action::ShowBossBar { player, .. } if player == "Tester"
        )),
        "expected BossBar.addPlayer to emit ShowBossBar, got {actions:?}"
    );
    assert!(
        actions.iter().any(|a| matches!(
            a,
            Action::BroadcastComponent { text_json } if text_json.contains("ScheduledTaskRan")
        )),
        "expected BukkitScheduler runTaskLater BroadcastComponent, got {actions:?}"
    );
    assert!(
        actions.iter().any(|a| matches!(a, Action::AddPassenger { vehicle_id, .. } if *vehicle_id < 0)),
        "expected GSit-style AddPassenger with allocated virtual entity_id, got {actions:?}"
    );
    assert!(
        actions.iter().any(|a| matches!(a, Action::ScoreboardObjective { name, .. } if name == "pts"))
            && actions.iter().any(|a| matches!(a, Action::ScoreboardScore { objective, score: Some(42), .. } if objective == "pts")),
        "expected live ScoreboardObjective + ScoreboardScore actions, got {actions:?}"
    );
    assert!(
        actions.iter().any(|a| matches!(a, Action::SetPdcEntry { key, .. } if key.ends_with(":rank"))),
        "expected live SetPdcEntry action for PDC, got {actions:?}"
    );

    // 3b. VoiceChat / Bungee Messenger roundtrip + PlayerToggleSneakEvent dismount
    host.post(Event::PluginMessage {
        player: "Tester".into(),
        channel: "voicechat:secret".into(),
        payload_b64: "cGluZw==".into(), // "ping"
    });
    assert!(host.wants_sync(SyncKind::PlayerToggleSneak));
    assert!(!host.sync_cancel(&Event::PlayerToggleSneak {
        name: "Tester".into(),
        sneaking: true,
    }));
    let msg_actions = wait_for_actions(&host, Duration::from_secs(5), |a| {
        a.iter().any(|x| matches!(x, Action::SendPluginMessage { channel, payload_b64, .. } if channel == "voicechat:secret" && payload_b64 == "cGluZw=="))
            && a.iter().any(|x| matches!(x, Action::RemovePassenger { .. }))
    });
    assert!(
        msg_actions.iter().any(|a| matches!(a, Action::SendPluginMessage { channel, payload_b64, .. } if channel == "voicechat:secret" && payload_b64 == "cGluZw==")),
        "expected Messenger echo SendPluginMessage, got {msg_actions:?}"
    );
    assert!(
        msg_actions.iter().any(|a| matches!(a, Action::RemovePassenger { .. })),
        "expected PlayerToggleSneakEvent -> leaveVehicle() RemovePassenger, got {msg_actions:?}"
    );

    // 4. Sync BlockBreakEvent & Paper AsyncChatEvent via real Paper HandlerList.
    assert!(host.wants_sync(SyncKind::BlockBreak), "plugin should register a BlockBreak listener");
    assert!(host.wants_sync(SyncKind::Chat), "plugin should register an AsyncChatEvent listener");
    assert!(host.sync_cancel(&Event::Chat {
        name: "Tester".into(),
        message: "this is forbidden_chat!".into(),
    }));
    assert!(!host.sync_cancel(&Event::Chat {
        name: "Tester".into(),
        message: "hello world".into(),
    }));
    assert!(host.sync_cancel(&Event::BlockBreak {
        name: "Tester".into(),
        x: 1,
        y: 2,
        z: 3,
        block: "minecraft:diamond_ore".into(),
    }));
    assert!(!host.sync_cancel(&Event::BlockBreak {
        name: "Tester".into(),
        x: 1,
        y: 2,
        z: 3,
        block: "minecraft:stone".into(),
    }));

    // 4b. Milestone 5B extended Paper events (AsyncPlayerPreLogin, PlayerInteractEntity, EntityDamageByEntity, PlayerTeleport, EntityExplode)
    assert!(host.wants_sync(SyncKind::PlayerPreLogin));
    assert!(host.sync_cancel(&Event::AsyncPlayerPreLogin {
        name: "BannedBot".into(),
        uuid: "00000000-0000-0000-0000-000000000099".into(),
        address: "127.0.0.1".into(),
    }));
    assert!(!host.sync_cancel(&Event::AsyncPlayerPreLogin {
        name: "GoodPlayer".into(),
        uuid: "00000000-0000-0000-0000-000000000098".into(),
        address: "127.0.0.1".into(),
    }));
    assert!(host.wants_sync(SyncKind::InteractEntity));
    assert!(host.sync_cancel(&Event::PlayerInteractEntity {
        name: "Tester".into(),
        entity_id: 42,
        entity_type: "minecraft:villager".into(),
        hand: "main_hand".into(),
    }));
    assert!(host.sync_cancel(&Event::EntityDamage {
        entity_id: 43,
        entity_type: "minecraft:zombie".into(),
        cause: "player".into(),
        amount: 99.0,
        attacker: Some("Tester".into()),
    }));
    assert!(host.sync_cancel(&Event::PlayerTeleport {
        name: "Tester".into(),
        from_dim: "minecraft:overworld".into(),
        to_dim: "minecraft:overworld".into(),
        x: 0.0,
        y: -150.0,
        z: 0.0,
        cause: "plugin".into(),
    }));
    assert!(host.sync_cancel(&Event::Explosion {
        dim: "minecraft:overworld".into(),
        x: 999.0,
        y: 64.0,
        z: 0.0,
        radius: 4.0,
        block_count: 10,
    }));

    // 5. Commands registered by all plugins (including paper-plugin.yml LifecycleEvents.COMMANDS).
    let cmds = host.commands();
    assert!(cmds.iter().any(|c| c == "hello"), "commands() should contain hello, got {cmds:?}");
    assert!(cmds.iter().any(|c| c == "demo"), "commands() should contain demo, got {cmds:?}");
    assert!(cmds.iter().any(|c| c == "nmsdemo"), "commands() should contain nmsdemo, got {cmds:?}");
    assert!(cmds.iter().any(|c| c == "moderncmd"), "commands() should contain moderncmd, got {cmds:?}");

    // 6. ProtocolLib / GrimAC Netty pipeline interception (injected on PlayerJoinEvent)
    assert!(host.wants_inbound_packets(), "NmsDemoPlugin should have enabled inbound Netty interception");
    assert!(host.wants_outbound_packets(), "NmsDemoPlugin should have enabled outbound Netty interception");

    // 6a. GrimAC cancels suspicious move (y = 9500 > 9000)
    let bad_move = encode_move_pos(1.0, 9500.0, 2.0, 1);
    assert_eq!(
        host.intercept_packet("Tester", PacketDirection::Inbound, &bad_move),
        PacketInterceptResult::Cancel,
        "GrimAC handler should cancel move with y > 9000"
    );

    // 6b. GrimAC rewrites move (y = 500 -> y = 64)
    let rewrite_move = encode_move_pos(3.0, 500.0, 4.0, 1);
    match host.intercept_packet("Tester", PacketDirection::Inbound, &rewrite_move) {
        PacketInterceptResult::Replace(mod_bytes) => {
            assert_eq!(mod_bytes[0], 30);
            let y = f64::from_be_bytes(mod_bytes[9..17].try_into().unwrap());
            assert_eq!(y, 64.0, "rewritten Y should be 64.0");
        }
        other => panic!("expected Replace with y=64.0, got {other:?}"),
    }

    // 6c. ProtocolLib cancels outbound packet id 999, allows id 45 (C_KEEP_ALIVE)
    let mut out_cancel = Vec::new();
    encode_varint(999, &mut out_cancel);
    out_cancel.push(42);
    assert_eq!(
        host.intercept_packet("Tester", PacketDirection::Outbound, &out_cancel),
        PacketInterceptResult::Cancel
    );
    let mut out_keepalive = Vec::new();
    encode_varint(45, &mut out_keepalive);
    out_keepalive.extend_from_slice(&123456789i64.to_be_bytes());
    assert_eq!(
        host.intercept_packet("Tester", PacketDirection::Outbound, &out_keepalive),
        PacketInterceptResult::Allow
    );

    // 6d. Milestone 5C PacketEventsAdapter typed play packet cancel & rewrite
    let mut carried_cancel = Vec::new();
    encode_varint(54, &mut carried_cancel); // S_SET_CARRIED_ITEM = 54
    carried_cancel.extend_from_slice(&7i16.to_be_bytes());
    assert_eq!(
        host.intercept_packet("Tester", PacketDirection::Inbound, &carried_cancel),
        PacketInterceptResult::Cancel,
        "PacketEventsAdapter should cancel S_SET_CARRIED_ITEM slot=7"
    );
    let mut carried_rewrite = Vec::new();
    encode_varint(54, &mut carried_rewrite);
    carried_rewrite.extend_from_slice(&4i16.to_be_bytes());
    match host.intercept_packet("Tester", PacketDirection::Inbound, &carried_rewrite) {
        PacketInterceptResult::Replace(bytes) => {
            assert_eq!(bytes[0], 54);
            let slot = i16::from_be_bytes([bytes[1], bytes[2]]);
            assert_eq!(slot, 2, "PacketEventsAdapter should rewrite slot 4 -> 2");
        }
        other => panic!("expected Replace with slot=2, got {other:?}"),
    }
    let mut health_rewrite = Vec::new();
    encode_varint(106, &mut health_rewrite); // C_SET_HEALTH = 106
    health_rewrite.extend_from_slice(&1.0f32.to_be_bytes());
    encode_varint(20, &mut health_rewrite);
    health_rewrite.extend_from_slice(&5.0f32.to_be_bytes());
    match host.intercept_packet("Tester", PacketDirection::Outbound, &health_rewrite) {
        PacketInterceptResult::Replace(bytes) => {
            assert_eq!(bytes[0], 106);
            let hp = f32::from_be_bytes(bytes[1..5].try_into().unwrap());
            assert_eq!(hp, 20.0, "PacketEventsAdapter should rewrite C_SET_HEALTH 1.0 -> 20.0");
        }
        other => panic!("expected Replace with health=20.0, got {other:?}"),
    }

    // 7. Command /nmsdemo -> FAWE LevelChunkSection binary JNI + Citizens NPC packets + CraftBukkit
    host.post(Event::Command {
        name: "Tester".into(),
        line: "/nmsdemo".into(),
    });
    let nms_actions = wait_for_actions(&host, Duration::from_secs(5), |a| {
        a.iter().any(|x| matches!(x, Action::Message { text, .. } if text.contains("NMS_OK")))
            && a.iter().any(|x| matches!(x, Action::SetChunkSection { .. }))
            && a.iter().filter(|x| matches!(x, Action::SendRawPacket { .. })).count() >= 3
    });
    assert!(
        nms_actions.iter().any(|a| matches!(
            a,
            Action::Message { player, text }
                if player == "Tester"
                && text.contains("NMS_OK pkg=org.bukkit.craftbukkit ver=5023 tag=ok")
                && text.contains("hm=70 biome=minecraft:plains")
        )),
        "expected CraftBukkit NMS_OK message, got {nms_actions:?}"
    );
    assert!(
        nms_actions.iter().any(|a| matches!(
            a,
            Action::SetChunkBiomes { dim, cx: 0, section_y: 4, cz: 0, biomes, .. }
                if dim == "minecraft:overworld" && biomes.len() == 64 && biomes[0] == 5
        )),
        "expected LevelChunkSection SetChunkBiomes with desert (5), got {nms_actions:?}"
    );
    assert!(
        nms_actions.iter().any(|a| matches!(
            a,
            Action::SetSectionLight { dim, cx: 0, section_y: 4, cz: 0, sky: false, data, .. }
                if dim == "minecraft:overworld" && data.len() == 2048 && data[0] == 0xFFu8
        )),
        "expected ThreadedLevelLightEngine SetSectionLight, got {nms_actions:?}"
    );
    assert!(
        nms_actions.iter().any(|a| matches!(
            a,
            Action::RelightChunks { dim, chunks, .. }
                if dim == "minecraft:overworld" && chunks == &vec![[0, 0]]
        )),
        "expected ThreadedLevelLightEngine RelightChunks, got {nms_actions:?}"
    );
    assert!(
        nms_actions.iter().any(|a| matches!(a, Action::MutateMobGoals { op: MobGoalOp::Clear, .. })),
        "expected GoalSelector Clear, got {nms_actions:?}"
    );
    assert!(
        nms_actions.iter().any(|a| matches!(
            a,
            Action::MutateMobGoals { op: MobGoalOp::AddKind { priority: 1, kind, .. }, .. }
                if kind == "look_at_player"
        )),
        "expected GoalSelector AddKind look_at_player, got {nms_actions:?}"
    );
    assert!(
        nms_actions.iter().any(|a| matches!(
            a,
            Action::SetMobAiState { no_ai: Some(false), .. }
        )),
        "expected SetMobAiState no_ai=false, got {nms_actions:?}"
    );

    // 7b. ServerTick triggers custom Java Goal -> Zombie.getNavigation().moveTo(12, 64, 12, 1.25)
    let mut goal_tick_actions = nms_actions.clone();
    if !goal_tick_actions.iter().any(|x| matches!(x, Action::MobControl { move_to: Some(_), .. })) {
        host.post(Event::ServerTick { tick: 1 });
        goal_tick_actions.extend(wait_for_actions(&host, Duration::from_secs(5), |a| {
            a.iter().any(|x| matches!(x, Action::MobControl { move_to: Some(_), .. }))
        }));
    }
    assert!(
        goal_tick_actions.iter().any(|a| matches!(
            a,
            Action::MobControl { move_to: Some([x, y, z, spd]), .. }
                if (*x - 12.0).abs() < 1e-6 && (*y - 64.0).abs() < 1e-6 && (*z - 12.0).abs() < 1e-6 && (*spd - 1.25).abs() < 1e-6
        )),
        "expected custom Java Goal MobControl move_to=(12,64,12,1.25), got {goal_tick_actions:?}"
    );

    // 7c. Legacy NMS / CraftBukkit / InventoryView / Material.GRASS / Class.forName remapper test
    host.post(Event::Command {
        name: "Tester".into(),
        line: "/legacynms".into(),
    });
    let legacy_actions = wait_for_actions(&host, Duration::from_secs(5), |a| {
        a.iter().any(|x| matches!(x, Action::Message { player, text } if player == "Tester" && text.contains("LEGACY_NMS_OK")))
    });
    assert!(
        legacy_actions.iter().any(|a| matches!(
            a,
            Action::Message { player, text } if player == "Tester" && text.contains("LEGACY_NMS_OK")
        )),
        "expected LegacyNmsDemo LEGACY_NMS_OK message, got {legacy_actions:?}"
    );
    assert!(
        nms_actions.iter().any(|a| matches!(
            a,
            Action::SetChunkSection { dim, cx: 0, section_y: 4, cz: 0, states, .. }
                if dim == "minecraft:overworld" && states.len() == 4096 && states[(0 << 8) | (2 << 4) | 1] == 57
        )),
        "expected FAWE binary SetChunkSection with diamond_block (57) at (1,0,2), got {nms_actions:?}"
    );
    let raw_ids: Vec<u8> = nms_actions
        .iter()
        .filter_map(|a| match a {
            Action::SendRawPacket { player, data } if player == "Tester" && !data.is_empty() => Some(data[0]),
            _ => None,
        })
        .collect();
    assert!(
        raw_ids.contains(&71) && raw_ids.contains(&1) && raw_ids.contains(&85),
        "expected Citizens NPC packets C_PLAYER_INFO_UPDATE(71), C_ADD_ENTITY(1), C_ROTATE_HEAD(85), got {raw_ids:?}"
    );

    // 8. ModernPaperDemo (`paper-plugin.yml`, Voice channels, Console dispatch, Folia, Virtual GUI, Teams)
    host.post(Event::ServerTick { tick: 1 });
    host.post(Event::PluginMessage {
        player: "Tester".into(),
        channel: "minecraft:register".into(),
        payload_b64: encode_base64(b"voicechat:secret\0plasmo:voice/v2"),
    });
    host.post(Event::Command {
        name: "Tester".into(),
        line: "/moderncmd voice".into(),
    });
    let voice_actions = wait_for_actions(&host, Duration::from_secs(5), |a| {
        a.iter().any(|x| matches!(x, Action::Message { player, text } if player == "Tester" && text.starts_with("VOICE_META")))
    });
    assert!(
        voice_actions.iter().any(|a| matches!(
            a,
            Action::Message { player, text }
                if player == "Tester"
                && text.contains("addr=true")
                && text.contains("locale=ru_ru")
                && text.contains("brand=fabric")
                && text.contains("chans=true")
                && text.contains("port=")
        )),
        "expected ModernPaperDemo VOICE_META message, got {voice_actions:?}"
    );

    // 8b. Console command dispatch via CommandFrom does not pollute onlineCount (onlineCount=1, only Tester)
    host.post(Event::CommandFrom {
        sender: CommandSender::Console,
        line: "/moderncmd".into(),
    });
    let console_actions = wait_for_actions(&host, Duration::from_secs(5), |a| {
        a.iter().any(|x| matches!(x, Action::Broadcast(t) if t.contains("MODERN_OK")))
    });
    assert!(
        console_actions.iter().any(|a| matches!(
            a,
            Action::Broadcast(t)
                if t.contains("MODERN_OK console=true onlineCount=1")
                && t.contains("probe=true")
                && t.contains("reg=true")
                && t.contains("foliaGlobal=true")
                && t.contains("foliaAsync=true")
                && t.contains("perm=true")
                && t.contains("win0=true")
                && t.contains("dep=true")
                && t.contains("alias=true")
        )),
        "expected MODERN_OK console=true onlineCount=1 broadcast, got {console_actions:?}"
    );

    // 8c. Virtual GUI + ItemMeta SNBT + GiveWithComponents + ScoreboardTeam + InventoryClickRich sync cancel
    host.post(Event::Command {
        name: "Tester".into(),
        line: "/moderncmd gui".into(),
    });
    let gui_actions = wait_for_actions(&host, Duration::from_secs(5), |a| {
        a.iter().any(|x| matches!(x, Action::OpenVirtualInventory { .. }))
            && a.iter().any(|x| matches!(x, Action::GiveWithComponents { .. }))
            && a.iter().any(|x| matches!(x, Action::ScoreboardTeam { name, .. } if name == "red"))
    });
    assert!(
        gui_actions.iter().any(|a| matches!(
            a,
            Action::OpenVirtualInventory { player, rows, title_json, slots }
                if player == "Tester"
                && *rows == 3
                && title_json.contains("ModernShop")
                && slots.iter().any(|(slot, item, count, snbt)| {
                    *slot == 13
                        && item == "minecraft:diamond_sword"
                        && *count == 1
                        && snbt.as_deref().is_some_and(|s| s.contains("Excalibur") && s.contains("sharpness"))
                })
        )),
        "expected OpenVirtualInventory(rows=3, ModernShop, slot 13 Excalibur sword), got {gui_actions:?}"
    );
    assert!(
        gui_actions.iter().any(|a| matches!(
            a,
            Action::GiveWithComponents { player, item, count, components_snbt }
                if player == "Tester"
                && item == "minecraft:diamond_sword"
                && *count == 1
                && components_snbt.as_deref().is_some_and(|s| s.contains("Excalibur") && s.contains("sharpness"))
        )),
        "expected GiveWithComponents diamond_sword with Excalibur+sharpness SNBT, got {gui_actions:?}"
    );
    assert!(
        gui_actions.iter().any(|a| matches!(
            a,
            Action::ScoreboardTeam { name, prefix_json, .. }
                if name == "red" && prefix_json.contains("[RED]")
        )),
        "expected ScoreboardTeam(name=red, prefix=[RED]), got {gui_actions:?}"
    );
    assert!(host.wants_sync(SyncKind::InventoryClick));
    assert!(host.sync_cancel(&Event::InventoryClickRich {
        name: "Tester".into(),
        window_id: 1,
        slot: 13,
        button: 0,
        mode: 0,
        item: "minecraft:diamond_sword".into(),
        count: 1,
        is_virtual: true,
    }));
    let click_actions = wait_for_actions(&host, Duration::from_secs(5), |a| {
        a.iter().any(|x| matches!(x, Action::Message { player, text } if player == "Tester" && text.contains("GUI_CLICK_CANCELLED")))
    });
    assert!(
        click_actions.iter().any(|a| matches!(
            a,
            Action::Message { player, text }
                if player == "Tester" && text.contains("GUI_CLICK_CANCELLED slot=13")
        )),
        "expected GUI_CLICK_CANCELLED slot=13 message, got {click_actions:?}"
    );

    // 8d. Virtual GUI A -> B transition leaves top=guiB and fires InventoryCloseEvent(GuiA, OPEN_NEW)
    host.post(Event::Command {
        name: "Tester".into(),
        line: "/moderncmd guiswitch".into(),
    });
    let switch_actions = wait_for_actions(&host, Duration::from_secs(5), |a| {
        a.iter().any(|x| matches!(x, Action::Message { player, text } if player == "Tester" && text.starts_with("GUI_SWITCH")))
    });
    assert!(
        switch_actions.iter().any(|a| matches!(
            a,
            Action::Message { player, text }
                if player == "Tester" && text.contains("GUI_SWITCH topIsB=true closedTitle=GuiA reason=OPEN_NEW")
        )),
        "expected GUI_SWITCH topIsB=true closedTitle=GuiA reason=OPEN_NEW, got {switch_actions:?}"
    );

    host.shutdown();
    let _ = std::fs::remove_dir_all(&dir);
}
