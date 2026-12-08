pub mod arurf;
pub mod conditional_items;
pub mod item_order;
pub mod lineup;
pub mod postgame;

use data_runtime::Dataset;
use shared_types::{
    get_tier_meta, hex_score_from_delta, insufficient_tier_meta, smoothed_delta,
    AugmentRecommendationCard, MIN_GAMES, SMOOTHING_GAMES,
};

pub use arurf::{build_arurf_recommendation, recommend_aram_spells, summoner_spell_name};
pub use conditional_items::analyze_enemy_counter;
pub use item_order::{plan_item_order, plan_item_order_with_augments};
pub use lineup::evaluate_5v5_lineup;
pub use postgame::review_match;

/// Evaluates 3 candidate Hextech Augment cards using the default `"balanced"` value mode.
pub fn evaluate_augment_offer(
    ds: &Dataset,
    hero_name: &str,
    candidate_names: &[String],
    stage: u8,
    confirmed_augments: &[String],
) -> Vec<AugmentRecommendationCard> {
    evaluate_augment_offer_with_mode(
        ds,
        hero_name,
        candidate_names,
        stage,
        confirmed_augments,
        "balanced",
    )
}

/// Prior strength per value mode. Larger values trust a row's raw win rate less and
/// pull small samples harder toward the hero's baseline.
/// - `balanced`: AramHex's recommended smoothing (300 games)
/// - `winrate`: trusts the observed win rate more (100 games)
/// - `highroll`: trusts even small, extreme samples (30 games)
/// - `stable`: only large samples can move far from neutral (1500 games)
pub fn smoothing_games_for_mode(mode: &str) -> f64 {
    match mode {
        "winrate" => 100.0,
        "highroll" => 30.0,
        "stable" => 1500.0,
        _ => SMOOTHING_GAMES,
    }
}

/// Evaluates candidate Hextech Augment cards for one hero under a selectable value mode.
///
/// The score comes only from this hero's observed record with the augment: the win rate
/// is shrunk toward the hero's own win rate and the difference is mapped to HexScore.
/// The round shift in `augment_stage_value_v1.json` (16.21, all heroes) is shown in the
/// reason but not scored: it is two patches old and mixes in game-length effects. An augment with no row or fewer than [`MIN_GAMES`]
/// games is marked `insufficient` and is never chosen as best. Mechanic links are shown
/// as notes and do not change the score; a known conflict with an owned augment forces
/// the lowest score.
pub fn evaluate_augment_offer_with_mode(
    ds: &Dataset,
    hero_name: &str,
    candidate_names: &[String],
    stage: u8,
    confirmed_augments: &[String],
    value_mode: &str,
) -> Vec<AugmentRecommendationCard> {
    let mode = value_mode.trim().to_ascii_lowercase();
    let k = smoothing_games_for_mode(&mode);
    let canonical_hero = ds.canonical_hero_name(hero_name);
    let hero_stats = ds
        .hero_augment_stats
        .get(canonical_hero)
        .map(|v| v.as_slice())
        .unwrap_or(&[]);

    let mut cards: Vec<AugmentRecommendationCard> = candidate_names
        .iter()
        .enumerate()
        .map(|(idx, cand_name)| {
            let row = hero_stats.iter().find(|r| r.augment_name == *cand_name);
            let cat = ds
                .augments_full
                .iter()
                .find(|a| a.augment_name == *cand_name);
            let rarity = row
                .map(|r| r.rarity.clone())
                .or_else(|| cat.map(|a| a.rarity.clone()))
                .unwrap_or_default();
            let augment_id = row
                .map(|r| r.augment_id)
                .or_else(|| cat.map(|a| a.augment_id))
                .unwrap_or(0);
            let stage_shift = ds
                .stage_shifts
                .get(cand_name)
                .and_then(|m| m.get(&stage))
                .copied()
                .unwrap_or(0.0);

            let mut synergy_note: Option<String> = None;
            let mut conflict_note: Option<String> = None;
            for chosen in confirmed_augments {
                for link in &ds.mechanic_pairs.links {
                    if (link.a_name == *cand_name && link.b_name == *chosen)
                        || (link.b_name == *cand_name && link.a_name == *chosen)
                    {
                        synergy_note = Some(format!(
                            "机制联动【{}】({})：{}",
                            chosen, link.family, link.reason
                        ));
                    }
                }
                for conf in &ds.mechanic_pairs.conflicts {
                    let chosen_is_a = conf.a_name == *chosen;
                    let cand_is_a = conf.a_name == *cand_name;
                    let chosen_in_b = conf.bs.iter().any(|b| b.name == *chosen);
                    let cand_in_b = conf.bs.iter().any(|b| b.name == *cand_name);
                    if (chosen_is_a && cand_in_b) || (cand_is_a && chosen_in_b) {
                        conflict_note = Some(format!(
                            "废卡冲突【{}】({})：{}",
                            chosen, conf.rule, conf.reason
                        ));
                    }
                }
            }

            let mode_tag = match mode.as_str() {
                "winrate" => " · 胜率优先",
                "highroll" => " · 爽局上限",
                "stable" => " · 稳健样本",
                _ => "",
            };

            let usable = row.filter(|r| r.games >= MIN_GAMES && r.hero_win_rate > 0.0);
            let (hex_score, tier_meta, win_rate, delta_wr, sample_size, pick_rate, reason) =
                match usable {
                    None => {
                        let games = row.map(|r| r.games).unwrap_or(0);
                        let why = if games > 0 {
                            format!("该英雄只有 {games} 场记录，样本过少")
                        } else {
                            "该英雄没有这张海克斯的记录".to_string()
                        };
                        (
                            0.0,
                            insufficient_tier_meta(),
                            row.map(|r| r.win_rate).unwrap_or(0.0),
                            0.0,
                            games,
                            row.map(|r| r.pick_rate).unwrap_or(0.0),
                            format!("{rarity} · {why}"),
                        )
                    }
                    Some(r) => {
                        let shrunk = smoothed_delta(r.wins, r.games, r.hero_win_rate, k);
                        let mut score = hex_score_from_delta(shrunk);
                        if conflict_note.is_some() {
                            score = hex_score_from_delta(-1.0);
                        }
                        let stage_tag = if stage_shift.abs() >= 0.005 {
                            format!(
                                " · 第 {} 轮参考 {}{:.1}%（16.21 全局，未计入评分）",
                                stage,
                                if stage_shift >= 0.0 { "+" } else { "" },
                                stage_shift * 100.0
                            )
                        } else {
                            String::new()
                        };
                        let low = if r.low_sample { " · 样本偏少" } else { "" };
                        (
                            score,
                            get_tier_meta(score),
                            r.win_rate,
                            r.delta_win_rate,
                            r.games,
                            r.pick_rate,
                            format!(
                                "{} · 胜率 {:.1}%（{} 场）· 比英雄平均 {}{:.1}% · 平滑后 {}{:.1}%{}{}{}",
                                rarity,
                                r.win_rate * 100.0,
                                r.games,
                                if r.delta_win_rate >= 0.0 { "+" } else { "" },
                                r.delta_win_rate * 100.0,
                                if shrunk >= 0.0 { "+" } else { "" },
                                shrunk * 100.0,
                                stage_tag,
                                low,
                                mode_tag
                            ),
                        )
                    }
                };

            let top_items = row
                .map(|r| r.top_items.iter().take(4).cloned().collect())
                .unwrap_or_default();

            AugmentRecommendationCard {
                slot: idx + 1,
                hero_name: hero_name.to_string(),
                augment_id,
                augment_name: cand_name.clone(),
                rarity,
                hex_score,
                hex_tier: tier_meta.tier,
                hex_label: tier_meta.label,
                hex_tier_color: tier_meta.color,
                win_rate,
                pick_rate,
                delta_win_rate: delta_wr,
                sample_size,
                stage_shift,
                reason,
                synergy_note,
                conflict_note,
                top_items,
                is_best: false,
            }
        })
        .collect();

    let best = cards
        .iter()
        .enumerate()
        .filter(|(_, c)| c.hex_tier != "insufficient")
        .max_by(|(_, a), (_, b)| {
            a.hex_score
                .total_cmp(&b.hex_score)
                .then(a.sample_size.cmp(&b.sample_size))
        })
        .map(|(i, _)| i);
    if let Some(i) = best {
        cards[i].is_best = true;
    }

    cards
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn workspace_dataset() -> Dataset {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .unwrap()
            .to_path_buf();
        Dataset::load_from_root(&root).expect("load dataset")
    }

    #[test]
    fn imported_scores_match_engine_formula() {
        let ds = workspace_dataset();
        let mut checked = 0;
        for rows in ds.hero_augment_stats.values() {
            for r in rows {
                let expected = hex_score_from_delta(smoothed_delta(
                    r.wins,
                    r.games,
                    r.hero_win_rate,
                    SMOOTHING_GAMES,
                ));
                // The importer rounds the baseline to 6 decimals; allow one rounding step.
                assert!(
                    (expected - r.hex_score).abs() <= 0.11,
                    "{}: file {} vs engine {}",
                    r.augment_name,
                    r.hex_score,
                    expected
                );
                checked += 1;
            }
        }
        if !ds.hero_augment_stats.is_empty() {
            assert!(checked > 1000);
        }
    }

    #[test]
    fn best_pick_follows_hero_record_and_skips_missing_rows() {
        let ds = workspace_dataset();
        let Some(rows) = ds.hero_augment_stats.get("寒冰射手") else {
            return;
        };
        let strong = rows.iter().find(|r| r.games >= 10_000).unwrap();
        let weak = rows.iter().rev().find(|r| r.games >= 10_000).unwrap();
        let names = vec![
            weak.augment_name.clone(),
            "并不存在的海克斯".to_string(),
            strong.augment_name.clone(),
        ];
        let cards = evaluate_augment_offer(&ds, "寒冰射手", &names, 1, &[]);
        assert_eq!(cards[1].hex_tier, "insufficient");
        assert!(!cards[1].is_best);
        assert!(cards[2].is_best, "{:?}", cards.iter().map(|c| c.hex_score).collect::<Vec<_>>());
        assert!(cards[2].hex_score > cards[0].hex_score);
    }

    #[test]
    fn tiny_samples_are_not_scored() {
        let ds = workspace_dataset();
        for (hero, rows) in &ds.hero_augment_stats {
            if let Some(tiny) = rows.iter().find(|r| r.games < MIN_GAMES) {
                let cards = evaluate_augment_offer(&ds, hero, &[tiny.augment_name.clone()], 1, &[]);
                assert_eq!(cards[0].hex_tier, "insufficient");
                assert!(!cards[0].is_best);
                return;
            }
        }
    }

    #[test]
    fn evaluates_augment_offer_and_conflict() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .unwrap()
            .to_path_buf();
        let ds = Dataset::load_from_root(&root).expect("load dataset");
        let cards = evaluate_augment_offer(
            &ds,
            "寒冰射手",
            &[
                "亮出你的剑".to_string(),
                "暴击飞弹".to_string(),
                "最终形态".to_string(),
            ],
            2,
            &["易损".to_string()],
        );
        assert_eq!(cards.len(), 3);
        assert_eq!(cards.iter().filter(|c| c.is_best).count(), 1);
    }

    #[test]
    fn evaluates_counter_and_5v5_lineup() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(|p| p.parent())
            .unwrap()
            .to_path_buf();
        let ds = Dataset::load_from_root(&root).expect("load dataset");
        let enemies: Vec<String> = ["疾风剑豪", "暗裔剑魔", "祖安狂人", "众星之子", "影流之主"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let counter = analyze_enemy_counter(&ds, "寒冰射手", &enemies);
        assert_eq!(counter.state, "ready");
        if !ds.champions.is_empty() {
            assert!(counter.anti_heal.is_some());
        }

        let allies: Vec<String> = ["寒冰射手", "光辉女郎", "探险家", "皮城女警", "深海泰坦"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let bench: Vec<String> = ["曙光女神", "卡牌大师"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let lineup = evaluate_5v5_lineup(&ds, &allies, &enemies, &bench, "寒冰射手");
        assert!(lineup.adjusted_win > 0.1 && lineup.adjusted_win < 0.9);
        assert_eq!(lineup.bench_suggestions.len(), 2);
    }
}
