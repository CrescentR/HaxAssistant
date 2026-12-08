use data_runtime::Dataset;
use serde_json::Value;
use shared_types::{EnemyCounterAnalysis, EnemyCounterItemSuggestion, FormulaItemRef};

/// Damage share at or above which the enemy team counts as physical- or magic-heavy.
pub const LEAN_SHARE: f64 = 0.64;
/// Enemies flagged as healers (top 20% heal per minute) needed before anti-heal is suggested.
pub const MIN_HEALERS: usize = 2;
/// Enemies flagged as tanks (top 20% damage taken per minute) needed before penetration is suggested.
pub const MIN_TANKS: usize = 2;

struct EnemyProfile {
    name: String,
    damage_per_minute: f64,
    physical: f64,
    magic: f64,
    healer: bool,
    tank: bool,
}

fn profile(ds: &Dataset, enemy: &str) -> Option<EnemyProfile> {
    let ch = ds.find_champion(enemy)?;
    let p: &Value = ds.postmatch_by_hero_id.get(&ch.id)?;
    Some(EnemyProfile {
        name: ch.hero.clone(),
        damage_per_minute: p.get("damagePerMinute")?.as_f64()?,
        physical: p.get("physicalShare")?.as_f64()?,
        magic: p.get("magicShare")?.as_f64()?,
        healer: p.get("isHealer").and_then(Value::as_bool).unwrap_or(false),
        tank: p.get("isTank").and_then(Value::as_bool).unwrap_or(false),
    })
}

fn suggest(option: &Option<FormulaItemRef>, condition: String) -> Option<EnemyCounterItemSuggestion> {
    let item = option.as_ref()?;
    let item_id = item.id.parse::<u32>().ok()?;
    let record = match (item.games, item.win_rate, item.delta) {
        (Some(g), Some(wr), Some(d)) => format!(
            "；本英雄出这件 {g} 场，胜率 {:.1}%（比该英雄平均 {}{:.1}%）",
            wr * 100.0,
            if d >= 0.0 { "+" } else { "" },
            d * 100.0
        ),
        _ => String::new(),
    };
    Some(EnemyCounterItemSuggestion {
        item_id,
        item_name: item.name.clone(),
        reason: format!("{condition}{record}"),
        lift: item.delta.unwrap_or(0.0),
    })
}

/// Recommends counter items for `ally_hero_name` against the enemy team.
///
/// The enemy side uses each hero's damage split and healer / tank flags from
/// `postmatch.json`; the item for each need is the ally hero's own most-held item in that
/// category (`hero_formula_items.json` `counterOptions`). `lift` is that item's smoothed
/// win-rate difference for the ally hero over all games, not a matchup-specific effect.
/// Algorithm matches `dataService.ts:analyzeEnemyCounter`.
pub fn analyze_enemy_counter(
    ds: &Dataset,
    ally_hero_name: &str,
    enemy_hero_names: &[String],
) -> EnemyCounterAnalysis {
    let profiles: Vec<EnemyProfile> = enemy_hero_names.iter().filter_map(|e| profile(ds, e)).collect();
    let total: f64 = profiles.iter().map(|p| p.damage_per_minute).sum();
    if profiles.is_empty() || total <= 0.0 {
        return EnemyCounterAnalysis {
            state: "waiting".to_string(),
            lean: "balanced".to_string(),
            physical_share: 0.0,
            magic_share: 0.0,
            true_share: 0.0,
            boots: None,
            anti_heal: None,
            defensive_items: Vec::new(),
            healers: Vec::new(),
        };
    }

    let physical_share = profiles.iter().map(|p| p.damage_per_minute * p.physical).sum::<f64>() / total;
    let magic_share = profiles.iter().map(|p| p.damage_per_minute * p.magic).sum::<f64>() / total;
    let true_share = (1.0 - physical_share - magic_share).max(0.0);
    let lean = if physical_share >= LEAN_SHARE {
        "physical"
    } else if magic_share >= LEAN_SHARE {
        "magic"
    } else {
        "balanced"
    };
    let healers: Vec<String> = profiles.iter().filter(|p| p.healer).map(|p| p.name.clone()).collect();
    let tanks: Vec<String> = profiles.iter().filter(|p| p.tank).map(|p| p.name.clone()).collect();

    let options = ds
        .formula_items_by_hero
        .get(ally_hero_name)
        .map(|b| b.counter_options.clone())
        .unwrap_or_default();
    let pct = |v: f64| v * 100.0;

    let boots = match lean {
        "physical" => suggest(&options.armor_boots, format!("敌方物理伤害占 {:.0}%", pct(physical_share))),
        "magic" => suggest(&options.mr_boots, format!("敌方魔法伤害占 {:.0}%", pct(magic_share))),
        _ => None,
    };
    let anti_heal = if healers.len() >= MIN_HEALERS {
        suggest(&options.anti_heal, format!("敌方高治疗英雄：{}", healers.join(" / ")))
    } else {
        None
    };

    let mut defensive_items = Vec::new();
    if tanks.len() >= MIN_TANKS {
        defensive_items.extend(suggest(&options.penetration, format!("敌方高承伤英雄：{}", tanks.join(" / "))));
    }
    match lean {
        "physical" => defensive_items.extend(suggest(
            &options.armor,
            format!("敌方物理伤害占 {:.0}%", pct(physical_share)),
        )),
        "magic" => defensive_items.extend(suggest(
            &options.magic_resist,
            format!("敌方魔法伤害占 {:.0}%", pct(magic_share)),
        )),
        _ => {}
    }

    EnemyCounterAnalysis {
        state: "ready".to_string(),
        lean: lean.to_string(),
        physical_share,
        magic_share,
        true_share,
        boots,
        anti_heal,
        defensive_items,
        healers,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn dataset() -> Option<Dataset> {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let ds = Dataset::load_from_root(&root).ok()?;
        (!ds.postmatch_by_hero_id.is_empty()).then_some(ds)
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn unknown_enemies_wait_instead_of_guessing() {
        let Some(ds) = dataset() else { return };
        let r = analyze_enemy_counter(&ds, "寒冰射手", &names(&["不存在的英雄"]));
        assert_eq!(r.state, "waiting");
        assert!(r.boots.is_none() && r.anti_heal.is_none() && r.defensive_items.is_empty());
    }

    #[test]
    fn physical_team_gets_the_heros_own_armor_items() {
        let Some(ds) = dataset() else { return };
        // Pick the five most physical enemies in the dataset.
        let mut physical: Vec<(&String, f64)> = ds
            .postmatch_by_hero_id
            .values()
            .filter_map(|v| Some((v.get("heroName")?.as_str()?, v.get("physicalShare")?.as_f64()?)))
            .filter_map(|(n, p)| ds.find_champion(n).map(|c| (&c.hero, p)))
            .collect();
        physical.sort_by(|a, b| b.1.total_cmp(&a.1));
        let enemies: Vec<String> = physical.iter().take(5).map(|(n, _)| (*n).clone()).collect();

        let r = analyze_enemy_counter(&ds, "寒冰射手", &enemies);
        assert_eq!(r.lean, "physical", "{}", r.physical_share);
        let options = &ds.formula_items_by_hero["寒冰射手"].counter_options;
        let boots = r.boots.expect("armor boots");
        let expected = options.armor_boots.as_ref().unwrap();
        assert_eq!(boots.item_id.to_string(), expected.id);
        assert_eq!(boots.lift, expected.delta.unwrap());
        assert!(boots.reason.contains("场"));
    }
}
