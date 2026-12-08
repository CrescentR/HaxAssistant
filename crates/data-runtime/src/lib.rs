use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use shared_types::{
    AugmentCatalogEntry, AugmentMechanicPairs, AugmentTrio, ChampionSummary, FormulaItemBuild,
    HeroAugmentStatRow, HeroBenchmark, ItemPrice,
};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HeroSkillOrder {
    #[serde(default)]
    pub order: String,
    #[serde(default)]
    pub seq: String,
    #[serde(default)]
    pub games: u64,
    #[serde(default)]
    pub pick_rate: f64,
    #[serde(default)]
    pub win_rate: f64,
    #[serde(default)]
    pub r_early: bool,
    #[serde(default)]
    pub r_basic: bool,
    #[serde(default)]
    pub no_next_point: bool,
    #[serde(default)]
    pub free: Option<[u8; 4]>,
    #[serde(default)]
    pub caps: Option<[u8; 4]>,
}

#[derive(Debug, Clone)]
pub struct Dataset {
    pub data_dir: PathBuf,
    pub runtime_meta: Value,
    pub manifest: Value,
    pub champions: Vec<ChampionSummary>,
    pub augments_full: Vec<AugmentCatalogEntry>,
    pub hero_augment_stats: HashMap<String, Vec<HeroAugmentStatRow>>,
    pub formula_items_by_hero: HashMap<String, FormulaItemBuild>,
    pub mechanic_pairs: AugmentMechanicPairs,
    pub stage_shifts: HashMap<String, HashMap<u8, f64>>,
    pub postmatch_by_hero_id: HashMap<String, Value>,
    pub hero_synergies_counters: HashMap<String, Value>,
    /// Item id -> price and recipe (`item_prices_v1.json`).
    pub item_prices: HashMap<String, ItemPrice>,
    /// Quantile levels shared by every entry of `hero_benchmarks`.
    pub benchmark_quantiles: Vec<f64>,
    /// Hero id -> per-minute benchmark distribution (`hero_postgame_benchmarks_v1.json`).
    pub hero_benchmarks: HashMap<String, HeroBenchmark>,
    /// Hero name -> strong three-augment combinations (`hero_augment_trios.json`).
    pub hero_augment_trios: HashMap<String, Vec<AugmentTrio>>,
    /// Hero id -> recommended 18-level skill order (`hero_skill_orders.json`).
    pub hero_skill_orders: HashMap<String, HeroSkillOrder>,
    pub item_names: HashMap<String, String>,
    /// Normalized alias -> canonical augment name (`augment_aliases.json`).
    pub augment_aliases: HashMap<String, String>,
}

fn read_json_or_default<T: DeserializeOwned + Default>(path: &Path) -> T {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str::<T>(&text).unwrap_or_default(),
        Err(_) => T::default(),
    }
}

fn read_value_or_null(path: &Path) -> Value {
    match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str::<Value>(&text).unwrap_or(Value::Null),
        Err(_) => Value::Null,
    }
}

impl Dataset {
    /// Resolve `data/` relative to a workspace or bundle root and load all JSON datasets into memory.
    pub fn load_from_root(root: &Path) -> Result<Self> {
        let data_dir = resolve_data_dir(root);

        let runtime_meta = read_value_or_null(&data_dir.join("runtime_meta.json"));
        let manifest = read_value_or_null(&data_dir.join("manifest.json"));
        let champions: Vec<ChampionSummary> = read_json_or_default(&data_dir.join("champions.json"));

        let augments_full: Vec<AugmentCatalogEntry> =
            if data_dir.join("augments_full.json").exists() {
                read_json_or_default(&data_dir.join("augments_full.json"))
            } else {
                read_json_or_default(&data_dir.join("augments.json"))
            };

        let hero_augment_stats: HashMap<String, Vec<HeroAugmentStatRow>> =
            read_json_or_default(&data_dir.join("hero_augment_stats.json"));

        let formula_doc = read_value_or_null(&data_dir.join("hero_formula_items.json"));
        let mut formula_items_by_hero: HashMap<String, FormulaItemBuild> = HashMap::new();
        if let Some(items) = formula_doc.get("items").and_then(|v| v.as_array()) {
            for item_val in items {
                if let Ok(build) = serde_json::from_value::<FormulaItemBuild>(item_val.clone()) {
                    formula_items_by_hero.insert(build.hero_name.clone(), build.clone());
                    formula_items_by_hero.insert(build.hero_id.clone(), build);
                }
            }
        }
        if let Some(alias_obj) = formula_doc.get("byAlias").and_then(|v| v.as_object()) {
            for (alias, val) in alias_obj {
                if !formula_items_by_hero.contains_key(alias) {
                    if let Ok(build) = serde_json::from_value::<FormulaItemBuild>(val.clone()) {
                        formula_items_by_hero.insert(alias.clone(), build);
                    }
                }
            }
        }
        // Index every champion's official title, short names, ddragon_key, and search terms
        // so LiveClientData names (e.g. "千珏", "Kindred", "永猎双子") always resolve cleanly.
        for c in &champions {
            let build = formula_items_by_hero
                .get(&c.hero)
                .or_else(|| formula_items_by_hero.get(&c.id))
                .cloned();
            if let Some(b) = build {
                formula_items_by_hero.entry(c.hero.clone()).or_insert_with(|| b.clone());
                formula_items_by_hero.entry(c.id.clone()).or_insert_with(|| b.clone());
                if let Some(ref full) = c.full_name {
                    formula_items_by_hero.entry(full.clone()).or_insert_with(|| b.clone());
                }
                if let Some(ref key) = c.ddragon_key {
                    formula_items_by_hero.entry(key.clone()).or_insert_with(|| b.clone());
                    formula_items_by_hero
                        .entry(key.to_ascii_lowercase())
                        .or_insert_with(|| b.clone());
                }
                if let Some(ref terms) = c.search_terms {
                    for t in terms {
                        formula_items_by_hero.entry(t.clone()).or_insert_with(|| b.clone());
                    }
                }
            }
        }

        let aliases_raw = read_value_or_null(&data_dir.join("augment_aliases.json"));
        let mut augment_aliases: HashMap<String, String> = HashMap::new();
        if let Some(obj) = aliases_raw.as_object() {
            for (k, v) in obj {
                let target = v
                    .as_str()
                    .or_else(|| v.as_array().and_then(|a| a.first()).and_then(Value::as_str));
                if let Some(t) = target {
                    augment_aliases.insert(k.trim().to_ascii_lowercase(), t.to_string());
                }
            }
        }
        for aug in &augments_full {
            if !aug.augment_name.is_empty() {
                augment_aliases
                    .entry(aug.augment_name.trim().to_ascii_lowercase())
                    .or_insert_with(|| aug.augment_name.clone());
            }
            if !aug.english_name.is_empty() && !aug.augment_name.is_empty() {
                augment_aliases
                    .entry(aug.english_name.trim().to_ascii_lowercase())
                    .or_insert_with(|| aug.augment_name.clone());
            }
        }

        let mechanic_pairs: AugmentMechanicPairs =
            read_json_or_default(&data_dir.join("augment_mechanic_pairs_v1.json"));

        let stage_doc = read_value_or_null(&data_dir.join("augment_stage_value_v1.json"));
        let mut stage_shifts: HashMap<String, HashMap<u8, f64>> = HashMap::new();
        if let Some(rows) = stage_doc.get("rows").and_then(|v| v.as_array()) {
            for row in rows {
                let Some(name) = row.get("name").and_then(|v| v.as_str()) else {
                    continue;
                };
                let Some(stage) = row.get("stage").and_then(|v| v.as_u64()) else {
                    continue;
                };
                let shift = row.get("shift").and_then(|v| v.as_f64()).unwrap_or(0.0);
                stage_shifts
                    .entry(name.to_string())
                    .or_default()
                    .insert(stage as u8, shift);
            }
        }

        let postmatch_by_hero_id: HashMap<String, Value> =
            read_json_or_default(&data_dir.join("postmatch.json"));
        let hero_synergies_counters: HashMap<String, Value> =
            read_json_or_default(&data_dir.join("hero_synergies_counters.json"));
        let item_names: HashMap<String, String> =
            read_json_or_default(&data_dir.join("item_names.json"));

        let prices_doc = read_value_or_null(&data_dir.join("item_prices_v1.json"));
        let item_prices: HashMap<String, ItemPrice> = prices_doc
            .get("items")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();

        let bench_doc = read_value_or_null(&data_dir.join("hero_postgame_benchmarks_v1.json"));
        let benchmark_quantiles: Vec<f64> = bench_doc
            .get("method")
            .and_then(|m| m.get("quantiles"))
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let hero_benchmarks: HashMap<String, HeroBenchmark> = bench_doc
            .get("heroes")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();

        let hero_augment_trios: HashMap<String, Vec<AugmentTrio>> =
            read_json_or_default(&data_dir.join("hero_augment_trios.json"));

        let skill_doc = read_value_or_null(&data_dir.join("hero_skill_orders.json"));
        let hero_skill_orders: HashMap<String, HeroSkillOrder> = skill_doc
            .get("champions")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();

        Ok(Self {
            data_dir,
            item_prices,
            benchmark_quantiles,
            hero_benchmarks,
            hero_augment_trios,
            hero_skill_orders,
            runtime_meta,
            manifest,
            champions,
            augments_full,
            hero_augment_stats,
            formula_items_by_hero,
            mechanic_pairs,
            stage_shifts,
            postmatch_by_hero_id,
            hero_synergies_counters,
            item_names,
            augment_aliases,
        })
    }

    pub fn patch(&self) -> &str {
        self.manifest
            .get("version")
            .and_then(Value::as_str)
            .or_else(|| self.runtime_meta.get("version").and_then(Value::as_str))
            .unwrap_or("16.22")
    }

    pub fn report_date(&self) -> &str {
        self.manifest
            .get("report_date")
            .and_then(Value::as_str)
            .or_else(|| self.runtime_meta.get("report_date").and_then(Value::as_str))
            .unwrap_or("2026-11-09")
    }

    pub fn find_champion(&self, name_or_id: &str) -> Option<&ChampionSummary> {
        let needle = name_or_id.trim();
        if needle.is_empty() {
            return None;
        }
        let lower = needle.to_ascii_lowercase();
        self.champions.iter().find(|c| {
            c.hero == needle
                || c.id == needle
                || c.full_name.as_deref() == Some(needle)
                || c.ddragon_key
                    .as_deref()
                    .is_some_and(|k| k.eq_ignore_ascii_case(needle))
                || c.search_terms
                    .as_ref()
                    .map(|terms| terms.iter().any(|t| t == needle || t.to_ascii_lowercase() == lower))
                    .unwrap_or(false)
        })
    }

    /// Resolve any champion title, short name, English key, or numeric ID to the canonical hero name.
    pub fn canonical_hero_name<'a>(&'a self, name_or_id: &'a str) -> &'a str {
        self.find_champion(name_or_id)
            .map(|c| c.hero.as_str())
            .unwrap_or(name_or_id)
    }

    /// Look up formula item build by canonical title, alias, English key, or numeric ID.
    pub fn formula_build_for(&self, name_or_id: &str) -> Option<&FormulaItemBuild> {
        let needle = name_or_id.trim();
        self.formula_items_by_hero
            .get(needle)
            .or_else(|| self.formula_items_by_hero.get(&needle.to_ascii_lowercase()))
            .or_else(|| {
                let canonical = self.canonical_hero_name(needle);
                self.formula_items_by_hero.get(canonical)
            })
    }

    /// Resolve an augment name or LCU localized alias into its canonical dataset augment name.
    pub fn resolve_augment_alias(&self, raw: &str) -> String {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        if let Some(canon) = self.augment_aliases.get(&trimmed.to_ascii_lowercase()) {
            return canon.clone();
        }
        trimmed.to_string()
    }

    /// Look up skill order for a hero by name, alias, key, or numeric id.
    pub fn skill_order_for(&self, hero_name_or_id: &str) -> Option<&HeroSkillOrder> {
        let trimmed = hero_name_or_id.trim();
        if trimmed.is_empty() {
            return None;
        }
        self.hero_skill_orders.get(trimmed).or_else(|| {
            let champ = self.find_champion(trimmed)?;
            self.hero_skill_orders.get(&champ.id)
        })
    }

    /// Given a hero's current champion level and `[Q, W, E, R]` ability ranks,
    /// compute `(next_skill_letter, unspent_points)` strictly respecting League's
    /// rank caps, free starting ranks (e.g. Karma/Elise/Nidalee/Jayce), and
    /// ultimate unlock levels (6/11/16).
    pub fn next_skill_point_for(
        &self,
        hero_name_or_id: &str,
        champion_level: u8,
        skill_levels: [u8; 4],
    ) -> (Option<String>, u8) {
        if champion_level == 0 {
            return (None, 0);
        }
        let Some(order) = self.skill_order_for(hero_name_or_id) else {
            return (None, 0);
        };
        if order.no_next_point || order.seq.is_empty() {
            return (None, 0);
        }

        let free = order.free.unwrap_or([0, 0, 0, 0]);
        let caps = order.caps.unwrap_or([5, 5, 5, 3]);
        let total_spent: u8 = skill_levels.iter().sum();
        let total_free: u8 = free.iter().sum();
        let points_spent = total_spent.saturating_sub(total_free);
        let level = champion_level.clamp(1, 18);
        let unspent = level.saturating_sub(points_spent);
        let max_points: u8 = caps.iter().sum::<u8>().saturating_sub(total_free);
        if points_spent >= max_points {
            return (None, 0);
        }

        // Evaluate legality for the level at which this next point will be spent.
        let eval_level = if unspent > 0 {
            level
        } else {
            (level + 1).min(18)
        };

        let can_upgrade = |slot: usize| -> bool {
            let cur = skill_levels[slot];
            if cur >= caps[slot] {
                return false;
            }
            if slot == 3 && !order.r_early && !order.r_basic {
                let r_cap_for_lvl = if eval_level >= 16 {
                    3
                } else if eval_level >= 11 {
                    2
                } else if eval_level >= 6 {
                    1
                } else {
                    0
                };
                return cur < r_cap_for_lvl.min(caps[3]);
            }
            let basic_cap_for_lvl = eval_level.div_ceil(2);
            cur < basic_cap_for_lvl.min(caps[slot])
        };

        let slot_of = |ch: char| -> Option<usize> {
            match ch {
                'Q' | 'q' => Some(0),
                'W' | 'w' => Some(1),
                'E' | 'e' => Some(2),
                'R' | 'r' => Some(3),
                _ => None,
            }
        };
        let letter_of = |slot: usize| -> &'static str {
            match slot {
                0 => "Q",
                1 => "W",
                2 => "E",
                _ => "R",
            }
        };

        // Target cumulative counts after spending `points_spent + 1` points along `seq`.
        let desired_len = (points_spent as usize + 1).min(order.seq.len());
        let mut target = free;
        for ch in order.seq.chars().take(desired_len) {
            if let Some(s) = slot_of(ch) {
                target[s] = target[s].saturating_add(1);
            }
        }

        // Priority 1: R if behind target and legally upgradeable.
        if skill_levels[3] < target[3] && can_upgrade(3) {
            return (Some("R".to_string()), unspent);
        }
        // Priority 2: any skill behind target in `seq` order (preferring the slot scheduled at `desired_len - 1`).
        if let Some(ch) = order.seq.chars().nth(desired_len.saturating_sub(1)) {
            if let Some(s) = slot_of(ch) {
                if skill_levels[s] < target[s] && can_upgrade(s) {
                    return (Some(letter_of(s).to_string()), unspent);
                }
            }
        }
        for s in 0..4 {
            if skill_levels[s] < target[s] && can_upgrade(s) {
                return (Some(letter_of(s).to_string()), unspent);
            }
        }
        // Priority 3: follow `order` priority (`QW`, `QE`, ...) then any legal remaining slot.
        for ch in order.order.chars() {
            if let Some(s) = slot_of(ch) {
                if can_upgrade(s) {
                    return (Some(letter_of(s).to_string()), unspent);
                }
            }
        }
        for s in [3, 0, 1, 2] {
            if can_upgrade(s) {
                return (Some(letter_of(s).to_string()), unspent);
            }
        }
        (None, unspent)
    }
}

pub fn resolve_data_dir(root: &Path) -> PathBuf {
    let candidates = [
        root.join("data"),
        root.join("resources").join("data"),
        root.to_path_buf(),
    ];
    for cand in candidates {
        if cand.join("champions.json").exists() || cand.join("runtime_meta.json").exists() {
            return cand;
        }
    }
    root.join("data")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_workspace_dataset() {
        let workspace_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .unwrap()
            .to_path_buf();
        let ds = Dataset::load_from_root(&workspace_root).expect("load dataset");
        if workspace_root.join("data/champions.json").exists() {
            assert!(!ds.champions.is_empty(), "champions should be loaded");
            assert!(!ds.augments_full.is_empty(), "augments should be loaded");
            assert!(!ds.mechanic_pairs.links.is_empty(), "mechanic links should be loaded");
            assert_eq!(ds.canonical_hero_name("千珏"), "永猎双子");
            assert_eq!(ds.canonical_hero_name("Kindred"), "永猎双子");
            assert_eq!(ds.canonical_hero_name("亚索"), "疾风剑豪");
            assert!(ds.formula_build_for("千珏").is_some());
            assert!(ds.formula_build_for("Kindred").is_some());
            let fiora = ds.find_champion("Fiora").expect("Fiora by ddragon_key");
            assert!(fiora.roles.iter().any(|r| r == "战士"));
            assert!(!fiora.roles.iter().any(|r| r == "辅助"));
            let yasuo = ds.find_champion("Yasuo").expect("Yasuo");
            assert!(yasuo.pick_rate > 0.05, "expected per-match pick_rate > 5%, got {}", yasuo.pick_rate);

            // Live skill point recommendations: Yasuo (seq QWEQQRQEQEREEWWRWW)
            assert_eq!(ds.next_skill_point_for("疾风剑豪", 4, [1, 1, 1, 0]), (Some("Q".into()), 1));
            assert_eq!(ds.next_skill_point_for("疾风剑豪", 6, [3, 1, 1, 0]), (Some("R".into()), 1));
            assert_eq!(ds.next_skill_point_for("疾风剑豪", 6, [3, 1, 1, 1]), (Some("Q".into()), 0));
            // Aphelios has no_next_point = true
            assert_eq!(ds.next_skill_point_for("523", 6, [0, 0, 0, 0]), (None, 0));
            // Karma (id 43) starts with 1 free point in R
            assert_eq!(ds.next_skill_point_for("43", 4, [1, 1, 1, 1]), (Some("Q".into()), 1));
        }
    }
}
