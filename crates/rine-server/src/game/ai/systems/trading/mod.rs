//! Vanilla 26.3 Villager & Wandering Trader trading, professions, reputation/gossips,
//! restocking, and Hero of the Village discounts.

pub mod catalog;
pub mod types;

pub use catalog::{
    generate_villager_level_offers, generate_wandering_trader_offers, job_site_profession,
    profession_display_key, profession_id, profession_name, profession_work_sound, villager_type_id,
    villager_type_name,
};
pub use types::{
    compute_sell_item, get_recipe_or_swapped, GossipContainer, GossipType, ItemCost,
    MerchantOffer, MerchantState, VillagerData, MAX_VILLAGER_LEVEL, MIN_VILLAGER_LEVEL,
    PROF_FARMER, PROF_LIBRARIAN, PROF_NITWIT, PROF_NONE, VTYPE_PLAINS,
};

use uuid::Uuid;

#[inline]
fn next_int(rng: &mut u64, bound: i32) -> i32 {
    if bound <= 1 {
        return 0;
    }
    *rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    (((*rng >> 16) as u32) % (bound as u32)) as i32
}

/// Outcome of executing one trade on a `MerchantState`.
#[derive(Clone, Copy, Debug, Default)]
pub struct TradeOutcome {
    pub pop_xp: i32,
    pub leveled_up: bool,
}

/// Ensures `m.offers` is populated for the merchant's current profession/level (`AbstractVillager.getOffers`).
pub fn ensure_offers<'a>(
    m: &'a mut MerchantState,
    rng: &mut u64,
    locate_structure: Option<&dyn Fn(&str) -> Option<(i32, i32)>>,
) -> &'a [MerchantOffer] {
    if m.offers.is_none() {
        let mut list = Vec::new();
        if m.is_wandering_trader {
            generate_wandering_trader_offers(rng, &mut list);
        } else if m.data.prof != PROF_NONE && m.data.prof != PROF_NITWIT {
            let max_lvl = m.data.level.clamp(MIN_VILLAGER_LEVEL, MAX_VILLAGER_LEVEL);
            for lvl in 1..=max_lvl {
                generate_villager_level_offers(m.data.prof, m.data.vtype, lvl, rng, locate_structure, &mut list);
            }
        }
        m.offers = Some(list);
    }
    m.offers.as_deref().unwrap_or(&[])
}

/// Vanilla `Villager.updateSpecialPrices`: resets discounts and applies gossip reputation + Hero of the Village.
pub fn update_special_prices(m: &mut MerchantState, player_uuid: Uuid, hero_amp: Option<u8>) {
    let Some(offers) = m.offers.as_mut() else { return };
    for o in offers.iter_mut() {
        o.special_price_diff = 0;
    }
    if m.is_wandering_trader {
        return;
    }
    let reputation = m.gossips.reputation(player_uuid);
    let hero_mod = hero_amp.map_or(0.0_f64, |amp| (0.3_f32 + 0.0625_f32 * (amp as f32)) as f64);
    for o in offers.iter_mut() {
        if reputation != 0 {
            o.special_price_diff -= ((reputation as f32) * o.price_multiplier).floor() as i32;
        }
        if hero_mod > 0.0 {
            let reduction = (hero_mod * (o.cost_a.count as f64)).floor() as i32;
            o.special_price_diff -= reduction.max(1);
        }
    }
}

/// Vanilla `Villager.processTrade` / `rewardTradeXp` and `WanderingTrader.rewardTradeXp`.
pub fn apply_trade(
    m: &mut MerchantState,
    offer_idx: usize,
    player_uuid: Uuid,
    rng: &mut u64,
    locate_structure: Option<&dyn Fn(&str) -> Option<(i32, i32)>>,
) -> TradeOutcome {
    let Some(offers) = m.offers.as_mut() else {
        return TradeOutcome::default();
    };
    let Some(offer) = offers.get_mut(offer_idx) else {
        return TradeOutcome::default();
    };
    offer.uses += 1;
    let reward_exp = offer.reward_exp;
    let offer_xp = offer.xp;

    let mut pop_xp = 3 + next_int(rng, 4);
    let mut leveled_up = false;
    if !m.is_wandering_trader {
        m.villager_xp += offer_xp;
        m.last_traded_player = Some(player_uuid);
        if VillagerData::can_level_up(m.data.level)
            && m.villager_xp >= VillagerData::max_xp_per_level(m.data.level)
        {
            m.data.level += 1;
            let lvl = m.data.level;
            let prof = m.data.prof;
            let vtype = m.data.vtype;
            if let Some(offers) = m.offers.as_mut() {
                generate_villager_level_offers(prof, vtype, lvl, rng, locate_structure, offers);
            }
            pop_xp += 5;
            leveled_up = true;
        }
    }

    TradeOutcome { pop_xp: if reward_exp { pop_xp } else { 0 }, leveled_up }
}

/// Vanilla `Villager.shouldRestock(ServerLevel)`.
pub fn should_restock(m: &mut MerchantState, game_time: i64, current_day: i64) -> bool {
    if m.is_wandering_trader {
        return false;
    }
    let half_day_passed = m.last_restock_time + 12_000;
    let mut is_new_day = game_time > half_day_passed;
    is_new_day |= m.last_restock_day > 0 && current_day > m.last_restock_day;
    m.last_restock_day = current_day;
    if is_new_day {
        let missed = 2 - m.restocks_today;
        if let Some(offers) = m.offers.as_mut() {
            if missed > 0 {
                for o in offers.iter_mut() {
                    o.uses = 0;
                }
            }
            for _ in 0..missed {
                for o in offers.iter_mut() {
                    o.update_demand();
                }
            }
        }
        m.last_restock_time = game_time;
        m.restocks_today = 0;
    }
    let allowed = m.restocks_today == 0 || (m.restocks_today < 2 && game_time > m.last_restock_time + 2400);
    let needs = m.offers.as_ref().is_some_and(|os| os.iter().any(MerchantOffer::needs_restock));
    allowed && needs
}

/// Vanilla `Villager.restock()`.
pub fn restock(m: &mut MerchantState, game_time: i64) {
    if let Some(offers) = m.offers.as_mut() {
        for o in offers.iter_mut() {
            o.update_demand();
            o.uses = 0;
        }
    }
    m.last_restock_time = game_time;
    m.restocks_today += 1;
}

/// Vanilla `Villager.maybeDecayGossip()`.
#[inline]
pub fn maybe_decay_gossip(m: &mut MerchantState, game_time: i64) {
    if m.is_wandering_trader {
        return;
    }
    if m.last_gossip_decay == 0 {
        m.last_gossip_decay = game_time;
    } else if game_time >= m.last_gossip_decay + 24_000 {
        m.gossips.decay();
        m.last_gossip_decay = game_time;
    }
}

/// Encodes `ClientboundMerchantOffersPacket` (26.3, packet ID 53).
pub fn encode_merchant_offers(
    window: i32,
    offers: &[MerchantOffer],
    level: i32,
    xp: i32,
    show_progress: bool,
    can_restock: bool,
) -> bytes::BytesMut {
    use rine_protocol::Writer;
    rine_protocol::frame::packet(rine_protocol::ids::play::C_MERCHANT_OFFERS, |b| {
        b.w_varint(window);
        b.w_varint(offers.len() as i32);
        for offer in offers {
            crate::components::write_item_cost(b, offer.cost_a.item, offer.cost_a.count, offer.cost_a.patch.as_deref());
            crate::out::write_stack(b, &offer.result);
            match &offer.cost_b {
                Some(cb) => {
                    b.w_bool(true);
                    crate::components::write_item_cost(b, cb.item, cb.count, cb.patch.as_deref());
                }
                None => b.w_bool(false),
            }
            b.w_bool(offer.is_out_of_stock());
            b.w_i32(offer.uses);
            b.w_i32(offer.max_uses);
            b.w_i32(offer.xp);
            b.w_i32(offer.special_price_diff);
            b.w_f32(offer.price_multiplier);
            b.w_i32(offer.demand);
        }
        b.w_varint(level);
        b.w_varint(xp);
        b.w_bool(show_progress);
        b.w_bool(can_restock);
    })
}

/// Vanilla `Villager.onReputationEventFrom`: `hurt = true` -> `VILLAGER_HURT`, `false` -> `VILLAGER_KILLED`.
#[inline]
pub fn on_villager_attacked(m: &mut MerchantState, attacker_uuid: Uuid, killed: bool) {
    if m.is_wandering_trader {
        return;
    }
    if killed {
        m.gossips.add(attacker_uuid, GossipType::MajorNegative, 25);
    } else {
        m.gossips.add(attacker_uuid, GossipType::MinorNegative, 25);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::components;
    use crate::stack::Stack;
    use rine_protocol::nbt::Tag;

    fn item(name: &str) -> u32 {
        rine_data::get().items.by_name(name).unwrap_or_else(|| panic!("missing item {name}")).id
    }

    #[test]
    fn villager_offer_generation_covers_all_13_professions_and_wandering_trader() {
        rine_data::init();
        let mut rng = 0x1234_5678_9ABC_DEF1_u64;
        for prof in 1..=14 {
            if prof == PROF_NITWIT {
                let mut m = MerchantState::new_villager(VTYPE_PLAINS);
                m.data.prof = prof;
                assert!(ensure_offers(&mut m, &mut rng, None).is_empty());
                continue;
            }
            for lvl in 1..=5 {
                let mut out = Vec::new();
                generate_villager_level_offers(prof, VTYPE_PLAINS, lvl, &mut rng, None, &mut out);
                let expected = if prof == PROF_LIBRARIAN && lvl == 5 { 3 } else { 2 };
                assert!(
                    !out.is_empty() && out.len() <= expected,
                    "prof={prof} lvl={lvl} got {} offers",
                    out.len()
                );
            }
        }
        let mut wt = MerchantState::new_wandering_trader();
        let offers = ensure_offers(&mut wt, &mut rng, None);
        assert_eq!(offers.len(), 9, "WanderingTrader has 2 buying + 2 uncommon + 5 common = 9 offers");
    }

    #[test]
    fn librarian_double_trade_price_and_water_bottle_cost_match_vanilla() {
        rine_data::init();
        let book = item("book");
        let enchanted_book = item("enchanted_book");
        let mut rng = 42u64;
        // Generate librarian books and verify stored_enchantments + book costB + emerald costA >= 5
        let mut found_book = false;
        for _ in 0..20 {
            let mut out = Vec::new();
            generate_villager_level_offers(PROF_LIBRARIAN, VTYPE_PLAINS, 1, &mut rng, None, &mut out);
            for o in out {
                if o.result.item == enchanted_book {
                    found_book = true;
                    assert!(o.result.has_component(components::ids().stored_enchantments));
                    assert_eq!(o.cost_b.as_ref().map(|c| (c.item, c.count)), Some((book, 1)));
                    assert!(o.cost_a.count >= 5 && o.cost_a.count <= 64);
                }
            }
        }
        assert!(found_book, "Librarian level 1 must offer enchanted book");

        // Water bottle exact component test for Wandering Trader buying trade
        let potion = item("potion");
        let mut water = Stack::new(potion, 1);
        water.set_component_nbt(components::ids().potion_contents, Tag::compound().with("potion", Tag::String("minecraft:water".into())));
        let mut invis = Stack::new(potion, 1);
        invis.set_component_nbt(components::ids().potion_contents, Tag::compound().with("potion", Tag::String("minecraft:invisibility".into())));

        let mut wt_rng = 7u64;
        let mut found_wb = false;
        for _ in 0..25 {
            let mut out = Vec::new();
            generate_wandering_trader_offers(&mut wt_rng, &mut out);
            for o in out {
                if o.cost_a.item == potion && o.cost_a.patch.is_some() {
                    found_wb = true;
                    assert!(o.cost_a.test(&water));
                    assert!(!o.cost_a.test(&invis));
                }
            }
        }
        assert!(found_wb);
    }

    #[test]
    fn discounts_demand_leveling_and_restock_follow_vanilla_formulas() {
        rine_data::init();
        let emerald = item("emerald");
        let bread = item("bread");
        let mut m = MerchantState::new_villager(VTYPE_PLAINS);
        m.data.prof = PROF_FARMER;
        m.offers = Some(vec![MerchantOffer::new(
            ItemCost::new(emerald, 10),
            None,
            Stack::new(bread, 6),
            12,
            10,
            0.2,
        )]);

        let player = Uuid::new_v4();
        // Hero of the Village I (amp = 0) -> floor(0.3 * 10) = 3 discount -> cost = 7
        update_special_prices(&mut m, player, Some(0));
        assert_eq!(m.offers.as_ref().unwrap()[0].modified_cost_a_count(), 7);

        // Positive reputation (cured zombie villager: MajorPositive 20 * 5 + MinorPositive 25 * 1 = 125)
        // floor(125 * 0.2) = 25, clamped to 1
        m.gossips.add(player, GossipType::MajorPositive, 20);
        m.gossips.add(player, GossipType::MinorPositive, 25);
        assert_eq!(m.gossips.reputation(player), 125);
        update_special_prices(&mut m, player, None);
        assert_eq!(m.offers.as_ref().unwrap()[0].modified_cost_a_count(), 1);

        // Execute trade -> xp 10 >= threshold[1]=10 -> levels up to 2 and unlocks level 2 trades!
        let mut rng = 99u64;
        let out = apply_trade(&mut m, 0, player, &mut rng, None);
        assert!(out.leveled_up);
        assert_eq!(m.data.level, 2);
        assert!(m.offers.as_ref().unwrap().len() > 1);
        assert_eq!(m.offers.as_ref().unwrap()[0].uses, 1);

        // Restock updates demand: 0 + 1 - (12 - 1) = -10, resets uses = 0
        assert!(should_restock(&mut m, 100, 0));
        restock(&mut m, 100);
        assert_eq!(m.offers.as_ref().unwrap()[0].uses, 0);
        assert_eq!(m.offers.as_ref().unwrap()[0].demand, -10);
        assert_eq!(m.restocks_today, 1);
    }
}
