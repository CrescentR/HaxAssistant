use data_runtime::Dataset;
use shared_types::{
    get_tier_meta, insufficient_tier_meta, BenchSuggestion, ChampionSummary, LineupEvaluation,
    SMOOTHING_GAMES,
};

/// A hero's strength in log-odds: its win rate shrunk toward 50% by [`SMOOTHING_GAMES`].
fn strength(ch: &ChampionSummary) -> Option<f64> {
    let wins = ch.wins?;
    if ch.games == 0 {
        return None;
    }
    let p = (wins as f64 + 0.5 * SMOOTHING_GAMES) / (ch.games as f64 + SMOOTHING_GAMES);
    Some((p / (1.0 - p)).ln())
}

fn sigmoid(x: f64) -> f64 {
    1.0 / (1.0 + (-x).exp())
}

/// Sum of hero strengths, plus the names that have no record.
fn team_strength(ds: &Dataset, team: &[String]) -> (f64, Vec<String>) {
    let mut sum = 0.0;
    let mut missing = Vec::new();
    for name in team {
        match ds.find_champion(name).and_then(strength) {
            Some(s) => sum += s,
            None => missing.push(name.clone()),
        }
    }
    (sum, missing)
}

/// Estimates the ally team's win probability from each hero's own win rate.
///
/// Each hero contributes the log-odds of its smoothed win rate; the estimate is
/// `sigmoid(sum(ally) - sum(enemy))`. With no enemies known (ARAM champion select) it is
/// the ally team against an average team. Synergy, counters and team composition are not
/// modelled: no published dataset has hero-pair results, so `correction` is always 0.
/// Bench `gain` is the change in this estimate when the local hero is swapped out.
/// Algorithm matches `dataService.ts:evaluate5v5Lineup`.
pub fn evaluate_5v5_lineup(
    ds: &Dataset,
    ally_names: &[String],
    enemy_names: &[String],
    bench_names: &[String],
    local_hero_name: &str,
) -> LineupEvaluation {
    let (ally, mut missing) = team_strength(ds, ally_names);
    let (enemy, enemy_missing) = team_strength(ds, enemy_names);
    missing.extend(enemy_missing);
    let win = sigmoid(ally - enemy);

    let mut notes = vec![format!(
        "按 {} 版本各英雄胜率估算，未计入英雄之间的配合与克制",
        ds.patch()
    )];
    if enemy_names.is_empty() {
        notes.push("敌方未知，按平均水平的对手估算".to_string());
    }
    if !missing.is_empty() {
        notes.push(format!("没有数据、按平均计算：{}", missing.join(" / ")));
    }

    let local = ds.find_champion(local_hero_name).and_then(strength);
    let mut bench_suggestions: Vec<BenchSuggestion> = bench_names
        .iter()
        .map(|name| {
            let ch = ds.find_champion(name);
            let s = ch.and_then(strength);
            let gain = match (local, s) {
                (Some(l), Some(b)) => sigmoid(ally - l + b - enemy) - win,
                _ => 0.0,
            };
            let tier = match (ch, s) {
                (Some(c), Some(_)) => get_tier_meta(c.hex_score),
                _ => insufficient_tier_meta(),
            };
            BenchSuggestion {
                hero_name: name.clone(),
                hero_id: ch.map(|c| c.id.clone()).unwrap_or_default(),
                hero_win_rate: ch.filter(|_| s.is_some()).map(|c| c.win_rate).unwrap_or(0.0),
                hex_score: ch.filter(|_| s.is_some()).map(|c| c.hex_score).unwrap_or(0.0),
                hex_label: tier.label,
                hex_color: tier.color,
                gain,
            }
        })
        .collect();
    bench_suggestions.sort_by(|a, b| b.gain.total_cmp(&a.gain));

    LineupEvaluation {
        base_win: win,
        adjusted_win: win,
        correction: 0.0,
        notes,
        bench_suggestions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn dataset() -> Option<Dataset> {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
        let ds = Dataset::load_from_root(&root).ok()?;
        (!ds.champions.is_empty()).then_some(ds)
    }

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn mirror_teams_are_even_and_stronger_heroes_win() {
        let Some(ds) = dataset() else { return };
        let mut by_wr: Vec<&ChampionSummary> = ds.champions.iter().filter(|c| c.games > 0).collect();
        by_wr.sort_by(|a, b| b.win_rate.total_cmp(&a.win_rate));
        let top: Vec<String> = by_wr[..5].iter().map(|c| c.hero.clone()).collect();
        let bottom: Vec<String> = by_wr[by_wr.len() - 5..].iter().map(|c| c.hero.clone()).collect();

        let even = evaluate_5v5_lineup(&ds, &top, &top, &[], &top[0]);
        assert!((even.adjusted_win - 0.5).abs() < 1e-9);
        let strong = evaluate_5v5_lineup(&ds, &top, &bottom, &[], &top[0]);
        assert!(strong.adjusted_win > 0.6, "{}", strong.adjusted_win);
        assert_eq!(strong.correction, 0.0);
    }

    #[test]
    fn bench_gain_matches_swapping_the_local_hero() {
        let Some(ds) = dataset() else { return };
        let allies = names(&["寒冰射手", "光辉女郎", "探险家", "皮城女警", "深海泰坦"]);
        let enemies = names(&["疾风剑豪", "暗裔剑魔", "祖安狂人", "众星之子", "影流之主"]);
        let r = evaluate_5v5_lineup(&ds, &allies, &enemies, &names(&["曙光女神", "不存在"]), "寒冰射手");
        let mut swapped = allies.clone();
        swapped[0] = "曙光女神".to_string();
        let direct = evaluate_5v5_lineup(&ds, &swapped, &enemies, &[], "曙光女神").adjusted_win;
        let b = r.bench_suggestions.iter().find(|b| b.hero_name == "曙光女神").unwrap();
        assert!((r.adjusted_win + b.gain - direct).abs() < 1e-9);
        let unknown = r.bench_suggestions.iter().find(|b| b.hero_name == "不存在").unwrap();
        assert_eq!(unknown.gain, 0.0);
        assert_eq!(unknown.hex_label, "暂无数据");
    }
}
