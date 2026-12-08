//! Item purchase order.
//!
//! Turns a hero's formula build plus the enemy-specific counter items into an
//! ordered shopping plan, credits components already in the inventory, and
//! says what the current gold can buy right now.

use std::collections::HashMap;

use data_runtime::Dataset;
use shared_types::{ItemPlan, ItemPlanStep, ItemPrice, ItemPurchase};

use crate::conditional_items::analyze_enemy_counter;

const BOOTS_ID: &str = "1001";

/// Inventory as a multiset of item ids.
type Inventory = HashMap<String, u32>;

fn inventory_from(owned_item_ids: &[u32]) -> Inventory {
    let mut inv = Inventory::new();
    for id in owned_item_ids {
        *inv.entry(id.to_string()).or_insert(0) += 1;
    }
    inv
}

fn take(inv: &mut Inventory, item_id: &str) -> bool {
    match inv.get_mut(item_id) {
        Some(count) if *count > 0 => {
            *count -= 1;
            true
        }
        _ => false,
    }
}

/// Gold needed to finish `item_id`, consuming matching components from `inv`.
/// Items missing from the price table cost 0 so they never block the plan.
fn remaining_cost(prices: &HashMap<String, ItemPrice>, inv: &mut Inventory, item_id: &str) -> u32 {
    if take(inv, item_id) {
        return 0;
    }
    let Some(price) = prices.get(item_id) else { return 0 };
    if price.from.is_empty() {
        return price.total;
    }
    price.base
        + price
            .from
            .iter()
            .map(|component| remaining_cost(prices, inv, component))
            .sum::<u32>()
}

/// True if `item_id` is, or is built from, `component_id`.
fn builds_from(prices: &HashMap<String, ItemPrice>, item_id: &str, component_id: &str) -> bool {
    if item_id == component_id {
        return true;
    }
    prices
        .get(item_id)
        .is_some_and(|p| p.from.iter().any(|c| builds_from(prices, c, component_id)))
}

/// Missing components of `item_id`, descending into any that are not owned.
/// Each entry is (component id, gold needed to get that component).
fn missing_components(
    prices: &HashMap<String, ItemPrice>,
    inv: &mut Inventory,
    item_id: &str,
    out: &mut Vec<(String, u32)>,
) {
    let Some(price) = prices.get(item_id) else { return };
    for component in &price.from {
        if take(inv, component) {
            continue;
        }
        let mut probe = inv.clone();
        let cost = remaining_cost(prices, &mut probe, component);
        out.push((component.clone(), cost));
    }
}

/// Greedy partial purchase toward `item_id`: the most expensive missing
/// component that fits, repeated; components too dear are broken down further.
fn buy_components(
    prices: &HashMap<String, ItemPrice>,
    inv: &mut Inventory,
    item_id: &str,
    gold: &mut u32,
    out: &mut Vec<ItemPurchase>,
) {
    let mut missing = Vec::new();
    let mut probe = inv.clone();
    missing_components(prices, &mut probe, item_id, &mut missing);
    missing.sort_by(|a, b| b.1.cmp(&a.1));

    for (component, cost) in missing {
        if cost == 0 {
            continue;
        }
        if cost <= *gold {
            *gold -= cost;
            // The sub-components it absorbs leave the inventory with it.
            let _ = remaining_cost(prices, inv, &component);
            out.push(ItemPurchase {
                item_name: item_name(prices, &component),
                item_id: component,
                cost,
            });
        } else {
            buy_components(prices, inv, &component, gold, out);
        }
    }
}

fn item_name(prices: &HashMap<String, ItemPrice>, item_id: &str) -> String {
    prices
        .get(item_id)
        .map(|p| p.name.clone())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| format!("装备 #{item_id}"))
}

struct Planned {
    id: String,
    name: String,
    kind: &'static str,
    reason: String,
    /// Alternative item IDs that satisfy the same unique-passive augment (e.g. Sunfire / Hollow Radiance).
    satisfied_by: Vec<String>,
}

struct BoundAugmentItem {
    id: String,
    name: String,
    reason: String,
    satisfied_by: Vec<String>,
}

/// Official Riot augments whose game text explicitly upgrades or requires specific items.
/// Item IDs are verified against `data/item_prices_v1.json`.
fn explicit_augment_bound_items(
    ds: &Dataset,
    hero_name: &str,
    enemy_lean: &str,
    owned_ids: &[String],
    confirmed_augments: &[String],
) -> Vec<BoundAugmentItem> {
    if confirmed_augments.is_empty() {
        return Vec::new();
    }
    let champ = ds.find_champion(hero_name);
    let roles = champ.map(|c| c.roles.as_slice()).unwrap_or(&[]);
    let is_mage = roles.iter().any(|r| r == "法师" || r == "辅助");
    let is_tank = roles.iter().any(|r| r == "坦克");
    let is_assassin = roles.iter().any(|r| r == "刺客");
    let core_ids: Vec<&str> = ds
        .formula_build_for(hero_name)
        .map(|b| b.core_items.iter().map(|it| it.id.as_str()).collect())
        .unwrap_or_default();

    let mut out = Vec::new();
    let mut push_item = |id: &str, reason: String, alts: &[&str]| {
        if out.iter().any(|x: &BoundAugmentItem| x.id == id) {
            return;
        }
        let name = item_name(&ds.item_prices, id);
        out.push(BoundAugmentItem {
            id: id.to_string(),
            name,
            reason,
            satisfied_by: alts.iter().map(|s| s.to_string()).collect(),
        });
    };

    for raw in confirmed_augments {
        let aug = ds.resolve_augment_alias(raw);
        match aug.as_str() {
            "升级：献祭" => {
                // Sunfire Aegis (3068) and Hollow Radiance (6664) share the unique Immolate passive.
                // Prefer Hollow Radiance vs magic-leaning teams (or if already owned), else Sunfire Aegis.
                let owns_radiance = owned_ids.iter().any(|id| id == "6664");
                let owns_sunfire = owned_ids.iter().any(|id| id == "3068");
                let primary = if owns_radiance || (!owns_sunfire && enemy_lean == "magic") {
                    "6664"
                } else {
                    "3068"
                };
                push_item(
                    primary,
                    "「升级：献祭」专属联动（日炎圣盾/璀璨回响二选一，献祭命中提供额外金币）"
                        .to_string(),
                    &["3068", "6664"],
                );
            }
            "升级：中娅" => push_item(
                "3157",
                "「升级：中娅」专属升级装备".to_string(),
                &["3157"],
            ),
            "升级：收集者" => push_item(
                "6676",
                "「升级：收集者」专属升级装备".to_string(),
                &["6676"],
            ),
            "升级：无尽之刃" => push_item(
                "3031",
                "「升级：无尽之刃」专属升级装备".to_string(),
                &["3031"],
            ),
            "升级：花晓之剑" => push_item(
                "4011",
                "「升级：花晓之剑」专属升级装备".to_string(),
                &["4011"],
            ),
            "升级：贪欲九头蛇" => push_item(
                "3074",
                "「升级：贪欲九头蛇」专属升级装备".to_string(),
                &["3074"],
            ),
            "升级：焚天" => push_item(
                "6610",
                "「升级：焚天」专属升级装备".to_string(),
                &["6610"],
            ),
            "升级：死亡之舞" => push_item(
                "6333",
                "「升级：死亡之舞」专属升级装备".to_string(),
                &["6333"],
            ),
            "升级：风暴狂涌" => push_item(
                "4646",
                "「升级：风暴狂涌」专属升级装备".to_string(),
                &["4646"],
            ),
            "钢化你心" => push_item(
                "3084",
                "「钢化你心」任务核心装备（叠加心之钢层数触发奖励）".to_string(),
                &["3084"],
            ),
            "沃格勒特的巫师帽" => {
                push_item(
                    "3089",
                    "「沃格勒特的巫师帽」任务必需装备（1/2）".to_string(),
                    &["3089"],
                );
                push_item(
                    "3157",
                    "「沃格勒特的巫师帽」任务必需装备（2/2）".to_string(),
                    &["3157"],
                );
            }
            "升级：耀光" => {
                let sheen_pool = ["3078", "3100", "6662", "3508"];
                let owned_sheen = sheen_pool
                    .iter()
                    .copied()
                    .find(|id| owned_ids.iter().any(|o| o == id));
                let core_sheen = sheen_pool
                    .iter()
                    .copied()
                    .find(|id| core_ids.contains(id));
                let chosen = owned_sheen
                    .or(core_sheen)
                    .unwrap_or(if is_mage {
                        "3100"
                    } else if is_tank {
                        "6662"
                    } else {
                        "3078"
                    });
                push_item(
                    chosen,
                    "「升级：耀光」专属联动（耀光系成装触发强化效果）".to_string(),
                    &sheen_pool,
                );
            }
            "终极九头蛇" => {
                let hydra_pool = ["3074", "3748", "6698", "6631"];
                let owned_hydra = hydra_pool
                    .iter()
                    .copied()
                    .find(|id| owned_ids.iter().any(|o| o == id));
                let core_hydra = hydra_pool
                    .iter()
                    .copied()
                    .find(|id| core_ids.contains(id));
                let chosen = owned_hydra
                    .or(core_hydra)
                    .unwrap_or(if is_tank {
                        "3748"
                    } else if is_assassin {
                        "6698"
                    } else {
                        "3074"
                    });
                push_item(
                    chosen,
                    "「终极九头蛇」专属联动（九头蛇系成装触发强化效果）".to_string(),
                    &hydra_pool,
                );
            }
            _ => {}
        }
    }
    out
}

fn item_id_string(val: &serde_json::Value) -> Option<String> {
    if let Some(n) = val.as_u64() {
        return (n > 0).then(|| n.to_string());
    }
    if let Some(s) = val.as_str() {
        let t = s.trim();
        return (!t.is_empty() && t != "0").then(|| t.to_string());
    }
    None
}

/// Collect real augment-paired legendary items from `ds.hero_augment_stats[hero]`
/// for the augments the player has already confirmed this match.
fn augment_paired_items(
    ds: &Dataset,
    hero_name: &str,
    confirmed_augments: &[String],
) -> Vec<(String, String, String, f64)> {
    if confirmed_augments.is_empty() {
        return Vec::new();
    }
    let canonical = ds.canonical_hero_name(hero_name);
    let Some(rows) = ds.hero_augment_stats.get(canonical) else {
        return Vec::new();
    };
    let mut picks: Vec<(String, String, String, f64)> = Vec::new();
    let mut seen_ids: Vec<String> = Vec::new();
    for aug_raw in confirmed_augments {
        let aug = ds.resolve_augment_alias(aug_raw);
        let Some(row) = rows
            .iter()
            .find(|r| r.augment_name == aug || r.augment_name == *aug_raw)
        else {
            continue;
        };
        // Pick the highest-winrate legendary (total >= 2000, non-boots) paired item.
        let best = row
            .top_items
            .iter()
            .filter_map(|it| {
                let id = item_id_string(&it.item_id)?;
                if seen_ids.contains(&id) || builds_from(&ds.item_prices, &id, BOOTS_ID) {
                    return None;
                }
                let price = ds.item_prices.get(&id).map(|p| p.total).unwrap_or(0);
                if price < 2000 {
                    return None;
                }
                let name = if !it.item_name.trim().is_empty() {
                    it.item_name.trim().to_string()
                } else {
                    item_name(&ds.item_prices, &id)
                };
                Some((id, name, it.win_rate))
            })
            .max_by(|a, b| a.2.total_cmp(&b.2));

        if let Some((id, name, wr)) = best {
            seen_ids.push(id.clone());
            picks.push((id, name, row.augment_name.clone(), wr));
        }
    }
    picks
}

/// Build order before inventory is considered: starters, then core items with
/// augment-paired items and counter items slotted in (boots after the 1st core
/// item, anti-heal after the 2nd, the top defensive item after the 3rd).
fn planned_sequence(
    ds: &Dataset,
    hero_name: &str,
    enemy_names: &[String],
    owned_ids: &[String],
    confirmed_augments: &[String],
) -> Vec<Planned> {
    let mut seq: Vec<Planned> = Vec::new();
    let Some(build) = ds.formula_build_for(hero_name) else {
        return seq;
    };

    for it in &build.starter_items {
        seq.push(Planned {
            id: it.id.clone(),
            name: it.name.clone(),
            kind: "starter",
            reason: "出门装".to_string(),
            satisfied_by: Vec::new(),
        });
    }

    let counter = analyze_enemy_counter(ds, hero_name, enemy_names);
    let direct_aug_items =
        explicit_augment_bound_items(ds, hero_name, &counter.lean, owned_ids, confirmed_augments);
    let stat_aug_items = augment_paired_items(ds, hero_name, confirmed_augments);

    let mut aug_by_id: HashMap<String, (String, Vec<String>, bool)> = HashMap::new();
    let mut priority_direct_items: Vec<Planned> = Vec::new();
    let mut extra_stat_aug_items: Vec<Planned> = Vec::new();

    for bound in direct_aug_items {
        if build.core_items.iter().any(|c| c.id == bound.id) {
            aug_by_id.insert(bound.id, (bound.reason, bound.satisfied_by, true));
        } else {
            priority_direct_items.push(Planned {
                id: bound.id,
                name: bound.name,
                kind: "augment",
                reason: bound.reason,
                satisfied_by: bound.satisfied_by,
            });
        }
    }
    for (id, name, aug_name, wr) in stat_aug_items {
        if aug_by_id.contains_key(&id) || priority_direct_items.iter().any(|p| p.id == id) {
            continue;
        }
        let reason = format!("因已选「{aug_name}」推荐（搭配胜率 {:.1}%）", wr * 100.0);
        if build.core_items.iter().any(|c| c.id == id) {
            aug_by_id.insert(id, (reason, Vec::new(), false));
        } else {
            extra_stat_aug_items.push(Planned {
                id,
                name,
                kind: "augment",
                reason,
                satisfied_by: Vec::new(),
            });
        }
    }

    // Slot direct item-upgrade augments (e.g. 升级：献祭 → 日炎圣盾/璀璨回响) at the front
    // of the core sequence so they immediately become the top build priority.
    for aug_it in priority_direct_items {
        if !seq.iter().any(|p| p.id == aug_it.id) {
            seq.push(aug_it);
        }
    }

    let mut after_core: HashMap<usize, Planned> = HashMap::new();
    let mut slot = |position: usize, suggestion: Option<&shared_types::EnemyCounterItemSuggestion>| {
        if let Some(s) = suggestion {
            after_core.insert(
                position,
                Planned {
                    id: s.item_id.to_string(),
                    name: s.item_name.clone(),
                    kind: "counter",
                    reason: s.reason.clone(),
                    satisfied_by: Vec::new(),
                },
            );
        }
    };
    slot(1, counter.boots.as_ref());
    slot(2, counter.anti_heal.as_ref());
    slot(3, counter.defensive_items.first());
    if !after_core.contains_key(&1) {
        if let Some(b) = &build.boots {
            let record = b
                .games
                .map(|g| format!("（本英雄最常出的鞋，{g} 场）"))
                .unwrap_or_default();
            after_core.insert(
                1,
                Planned {
                    id: b.id.clone(),
                    name: b.name.clone(),
                    kind: "counter",
                    reason: format!("鞋子{record}"),
                    satisfied_by: Vec::new(),
                },
            );
        }
    }

    // Emit any core item upgraded by a direct augment first, then remaining core items.
    let mut core_ordered: Vec<(usize, &shared_types::FormulaItemRef)> =
        build.core_items.iter().enumerate().collect();
    core_ordered.sort_by_key(|(idx, it)| {
        let is_direct = aug_by_id.get(&it.id).map(|x| x.2).unwrap_or(false);
        (!is_direct, *idx)
    });

    let mut inserted_extra_aug = false;
    for (slot_pos, (orig_idx, it)) in core_ordered.into_iter().enumerate() {
        let (kind, reason, satisfied_by) = if let Some((r, alts, _)) = aug_by_id.get(&it.id) {
            ("augment", r.clone(), alts.clone())
        } else {
            (
                "core",
                match (it.games, it.win_rate) {
                    (Some(g), Some(wr)) => {
                        format!("核心第 {} 件（{g} 场，胜率 {:.1}%）", orig_idx + 1, wr * 100.0)
                    }
                    _ => format!("核心第 {} 件", orig_idx + 1),
                },
                Vec::new(),
            )
        };
        if !seq.iter().any(|p| p.id == it.id) {
            seq.push(Planned {
                id: it.id.clone(),
                name: it.name.clone(),
                kind,
                reason,
                satisfied_by,
            });
        }
        if let Some(extra) = after_core.remove(&(slot_pos + 1)) {
            let duplicate = seq.iter().any(|p| p.id == extra.id);
            if !duplicate {
                seq.push(extra);
            }
        }
        // Slot statistical augment-paired legendary item right after 1st core + boots.
        if slot_pos == 0 && !inserted_extra_aug && !extra_stat_aug_items.is_empty() {
            inserted_extra_aug = true;
            for aug_it in extra_stat_aug_items.drain(..) {
                if !seq.iter().any(|p| p.id == aug_it.id) {
                    seq.push(aug_it);
                }
            }
        }
    }
    for aug_it in extra_stat_aug_items {
        if !seq.iter().any(|p| p.id == aug_it.id) {
            seq.push(aug_it);
        }
    }
    seq
}

/// Plan the purchase order for `hero_name` without confirmed-augment overrides.
pub fn plan_item_order(
    ds: &Dataset,
    hero_name: &str,
    current_gold: f64,
    owned_item_ids: &[u32],
    enemy_names: &[String],
) -> ItemPlan {
    plan_item_order_with_augments(ds, hero_name, current_gold, owned_item_ids, enemy_names, &[])
}

/// Plan the purchase order for `hero_name`, incorporating confirmed augments'
/// real `top_items` pairings when present in the dataset.
pub fn plan_item_order_with_augments(
    ds: &Dataset,
    hero_name: &str,
    current_gold: f64,
    owned_item_ids: &[u32],
    enemy_names: &[String],
    confirmed_augments: &[String],
) -> ItemPlan {
    let prices = &ds.item_prices;
    let gold = current_gold.max(0.0).floor() as u32;
    let mut plan = ItemPlan {
        hero_name: hero_name.to_string(),
        current_gold: gold,
        gold_after: gold,
        ..ItemPlan::default()
    };

    let owned_ids: Vec<String> = owned_item_ids.iter().map(|id| id.to_string()).collect();
    let sequence = planned_sequence(ds, hero_name, enemy_names, &owned_ids, confirmed_augments);
    if sequence.is_empty() {
        plan.note = "暂无该英雄的公式出装数据".to_string();
        return plan;
    }

    let owns_boots = owned_ids.iter().any(|id| builds_from(prices, id, BOOTS_ID));
    // Starters are skipped once the inventory is worth more than they are:
    // by then they have been bought or built into something else.
    let inventory_value: u32 = owned_ids
        .iter()
        .filter_map(|id| prices.get(id))
        .map(|p| p.total)
        .sum();
    let starter_value: u32 = sequence
        .iter()
        .filter(|p| p.kind == "starter")
        .filter_map(|p| prices.get(&p.id))
        .map(|p| p.total)
        .sum();
    let past_starters = inventory_value > 0 && inventory_value >= starter_value;

    let mut inv = inventory_from(owned_item_ids);
    for planned in &sequence {
        let total_cost = prices.get(&planned.id).map(|p| p.total).unwrap_or(0);
        let is_boots_upgrade = planned.kind == "counter" && builds_from(prices, &planned.id, BOOTS_ID);

        let satisfied_alt = !planned.satisfied_by.is_empty()
            && planned
                .satisfied_by
                .iter()
                .any(|alt| owned_ids.iter().any(|o| o == alt));
        let (owned, remaining) = if planned.kind == "starter" && past_starters {
            let _ = take(&mut inv, &planned.id);
            (true, 0)
        } else if satisfied_alt {
            for alt in &planned.satisfied_by {
                if take(&mut inv, alt) {
                    break;
                }
            }
            (true, 0)
        } else if is_boots_upgrade
            && owns_boots
            && !owned_ids.contains(&planned.id)
            && !owned_ids.iter().any(|id| id == BOOTS_ID)
        {
            // Already wearing a different upgraded pair: don't ask for a second.
            (true, 0)
        } else {
            let cost = remaining_cost(prices, &mut inv, &planned.id);
            (cost == 0 && total_cost > 0, cost)
        };

        plan.steps.push(ItemPlanStep {
            item_id: planned.id.clone(),
            item_name: planned.name.clone(),
            kind: planned.kind.to_string(),
            total_cost,
            remaining_cost: remaining,
            owned,
            reason: planned.reason.clone(),
        });
    }

    // Spend the gold in build order; partial progress goes into components.
    // `remaining_cost` already credited what is owned, so a fresh inventory is
    // replayed for the component breakdown.
    let mut gold_left = gold;
    let mut shop_inv = inventory_from(owned_item_ids);
    let mut first_unowned: Option<ItemPlanStep> = None;
    let mut blocked_on: Option<(ItemPlanStep, u32)> = None;

    for step in &plan.steps {
        if step.owned {
            let _ = remaining_cost(prices, &mut shop_inv, &step.item_id);
            continue;
        }
        if first_unowned.is_none() {
            first_unowned = Some(step.clone());
        }
        if step.remaining_cost <= gold_left {
            gold_left -= step.remaining_cost;
            let _ = remaining_cost(prices, &mut shop_inv, &step.item_id);
            plan.buy_now.push(ItemPurchase {
                item_id: step.item_id.clone(),
                item_name: step.item_name.clone(),
                cost: step.remaining_cost,
            });
        } else {
            let before = gold_left;
            buy_components(prices, &mut shop_inv, &step.item_id, &mut gold_left, &mut plan.buy_now);
            let spent = before - gold_left;
            blocked_on = Some((step.clone(), step.remaining_cost - spent));
            break;
        }
    }

    plan.gold_after = gold_left;
    plan.next_item = first_unowned;
    plan.note = match (&plan.next_item, &blocked_on) {
        (None, _) => "出装已成型，剩余金币可补药水或换装".to_string(),
        (Some(_), Some((step, short))) => {
            plan.gold_short = short.saturating_sub(gold_left);
            if plan.buy_now.is_empty() {
                format!("攒钱：距离【{}】还差 {} 金币", step.item_name, plan.gold_short)
            } else {
                format!(
                    "先买散件，距离【{}】还差 {} 金币",
                    step.item_name, plan.gold_short
                )
            }
        }
        (Some(_), None) => "金币足够买完整套出装".to_string(),
    };
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn dataset() -> Option<Dataset> {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .unwrap()
            .to_path_buf();
        if !root.join("data/item_prices_v1.json").exists() {
            return None;
        }
        Dataset::load_from_root(&root).ok()
    }

    fn price_table() -> HashMap<String, ItemPrice> {
        // 9000 (3000) = 400 recipe + two 9001 (900 each) + 9002 (800)
        // 9001 (900)  = 500 recipe + 9003 (400)
        let mk = |name: &str, total, base, from: &[&str]| ItemPrice {
            name: name.to_string(),
            total,
            base,
            from: from.iter().map(|s| s.to_string()).collect(),
        };
        HashMap::from([
            ("9000".to_string(), mk("大件", 3000, 400, &["9001", "9002", "9001"])),
            ("9001".to_string(), mk("腰带", 900, 500, &["9003"])),
            ("9002".to_string(), mk("护符", 800, 800, &[])),
            ("9003".to_string(), mk("水晶", 400, 400, &[])),
        ])
    }

    #[test]
    fn remaining_cost_credits_owned_components_once() {
        let prices = price_table();
        assert_eq!(remaining_cost(&prices, &mut Inventory::new(), "9000"), 3000);
        // One belt owned: only one of the two belt slots is credited.
        assert_eq!(remaining_cost(&prices, &mut inventory_from(&[9001]), "9000"), 2100);
        assert_eq!(
            remaining_cost(&prices, &mut inventory_from(&[9001, 9001, 9002]), "9000"),
            400
        );
        // A crystal counts toward a belt that is not built yet.
        assert_eq!(remaining_cost(&prices, &mut inventory_from(&[9003]), "9000"), 2600);
        assert_eq!(remaining_cost(&prices, &mut inventory_from(&[9000]), "9000"), 0);
    }

    #[test]
    fn partial_gold_buys_the_dearest_components_that_fit() {
        let prices = price_table();
        let mut gold = 1400;
        let mut bought = Vec::new();
        buy_components(&prices, &mut Inventory::new(), "9000", &mut gold, &mut bought);
        let ids: Vec<&str> = bought.iter().map(|b| b.item_id.as_str()).collect();
        // Belt (900) first, then a crystal (400) toward the second belt.
        assert_eq!(ids, vec!["9001", "9003"]);
        assert_eq!(gold, 100);
    }

    #[test]
    fn plans_full_build_for_a_real_hero() {
        let Some(ds) = dataset() else { return };
        let plan = plan_item_order(&ds, "寒冰射手", 1400.0, &[], &[]);
        assert!(plan.steps.iter().any(|s| s.kind == "starter"));
        assert_eq!(plan.steps.iter().filter(|s| s.kind == "core").count(), 4);
        assert_eq!(plan.next_item.as_ref().unwrap().kind, "starter");
        let spent: u32 = plan.buy_now.iter().map(|b| b.cost).sum();
        assert_eq!(spent + plan.gold_after, 1400);
        assert!(!plan.buy_now.is_empty());
    }

    #[test]
    fn owned_items_are_skipped_and_counter_items_are_inserted() {
        let Some(ds) = dataset() else { return };
        let enemies: Vec<String> = ["疾风剑豪", "暗裔剑魔", "祖安狂人", "影流之主", "无双剑姬"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        // Owns the first core item of the imported build.
        let first: u32 = ds.formula_items_by_hero["寒冰射手"].core_items[0].id.parse().unwrap();
        let plan = plan_item_order(&ds, "寒冰射手", 300.0, &[first], &enemies);
        let first_core = plan.steps.iter().find(|s| s.kind == "core").unwrap();
        assert!(first_core.owned);
        assert!(plan.steps.iter().filter(|s| s.kind == "starter").all(|s| s.owned));
        assert!(plan.steps.iter().any(|s| s.kind == "counter"));
        let next = plan.next_item.as_ref().unwrap();
        assert!(!next.owned);
        assert!(plan.gold_short > 0);
        assert!(plan.note.contains(&next.item_name));
    }

    #[test]
    fn unknown_hero_returns_an_empty_plan_with_a_note() {
        let Some(ds) = dataset() else { return };
        let plan = plan_item_order(&ds, "不存在的英雄", 5000.0, &[], &[]);
        assert!(plan.steps.is_empty());
        assert!(!plan.note.is_empty());
    }

    #[test]
    fn confirmed_augment_promotes_real_paired_item() {
        let Some(ds) = dataset() else { return };
        let plan = plan_item_order_with_augments(
            &ds,
            "疾风剑豪",
            3200.0,
            &[],
            &[],
            &["命运之武器".to_string()],
        );
        let aug_step = plan.steps.iter().find(|s| s.kind == "augment");
        assert!(aug_step.is_some(), "命运之武器 should promote a real paired item");
        let step = aug_step.unwrap();
        assert!(step.reason.contains("命运之武器"));

        // Direct item-upgrade augment: 升级：献祭 recommends Sunfire (3068) or Hollow Radiance (6664)
        let immolate_plan = plan_item_order_with_augments(
            &ds,
            "诺克萨斯之手",
            1000.0,
            &[6697, 3111], // owns Hubris + Mercs (past starters)
            &[],
            &["升级：献祭".to_string()],
        );
        let next = immolate_plan.next_item.as_ref().expect("next item should be immolate item");
        assert_eq!(next.kind, "augment");
        assert!(next.item_id == "3068" || next.item_id == "6664");
        assert!(next.reason.contains("升级：献祭"));

        // Owning Hollow Radiance (6664) marks 升级：献祭 satisfied
        let done_plan = plan_item_order_with_augments(
            &ds,
            "诺克萨斯之手",
            1000.0,
            &[6697, 3111, 6664],
            &[],
            &["升级：献祭".to_string()],
        );
        let immolate_step = done_plan.steps.iter().find(|s| s.kind == "augment").unwrap();
        assert!(immolate_step.owned);
    }
}
