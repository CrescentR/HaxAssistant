use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TierMeta {
    pub tier: String,
    pub label: String,
    pub color: String,
    pub bg: String,
}

// Scoring shared with `scripts/import_aramhex.py` and `apps/desktop/src/utils/hexScore.ts`.
// The three implementations are checked against the same test vectors.

/// Prior strength (in games) used to shrink a win rate toward its baseline.
/// AramHex recommends `(wins + baseline * k) / (games + k)` with k around 300.
pub const SMOOTHING_GAMES: f64 = 300.0;
/// Rows with fewer games are shown as "暂无数据" and never picked as best.
pub const MIN_GAMES: u64 = 20;

/// Win-rate difference from `baseline` after shrinking toward `baseline` with prior strength `k`.
pub fn smoothed_delta(wins: u64, games: u64, baseline: f64, k: f64) -> f64 {
    if games == 0 {
        return 0.0;
    }
    (wins as f64 + baseline * k) / (games as f64 + k) - baseline
}

/// Maps a win-rate difference (probability units, 0.01 = 1 pp) to HexScore; 60 is neutral.
pub fn hex_score_from_delta(delta: f64) -> f64 {
    let dpp = delta * 100.0;
    let x = dpp.abs() - 0.35;
    let score = if x <= 0.0 {
        60.0
    } else {
        let mag = 28.0 * (1.0 + x / 0.8).log10();
        if dpp > 0.0 {
            60.0 + mag
        } else {
            60.0 - mag
        }
    };
    (score.clamp(30.0, 99.0) * 10.0).round() / 10.0
}

fn tier(tier: &str, label: &str, color: &str, bg: &str) -> TierMeta {
    TierMeta {
        tier: tier.to_string(),
        label: label.to_string(),
        color: color.to_string(),
        bg: bg.to_string(),
    }
}

/// Five-tier HexScore classification matching `apps/desktop/src/utils/hexScore.ts`.
pub fn get_tier_meta(score: f64) -> TierMeta {
    if score >= 85.0 {
        tier("hang", "夯", "#c41e3a", "rgba(196, 30, 58, 0.18)")
    } else if score >= 73.0 {
        tier("top", "顶级", "#b4520c", "rgba(180, 82, 12, 0.18)")
    } else if score >= 63.0 {
        tier("elite", "人上人", "#7d6020", "rgba(125, 96, 32, 0.18)")
    } else if score >= 48.0 {
        tier("npc", "NPC", "#5a7a8a", "rgba(90, 122, 138, 0.18)")
    } else {
        tier("trap", "拉完了", "#7a3aa8", "rgba(122, 58, 168, 0.18)")
    }
}

/// Tier shown when there is no row or fewer than [`MIN_GAMES`] games.
pub fn insufficient_tier_meta() -> TierMeta {
    tier("insufficient", "暂无数据", "#8a8a8a", "rgba(138, 138, 138, 0.18)")
}

#[cfg(test)]
mod tests {
    use super::*;

    // Same vectors as `scripts/import_aramhex.py` and `hexScore.ts`.
    #[test]
    fn score_vectors() {
        assert_eq!(hex_score_from_delta(0.0), 60.0);
        assert_eq!(hex_score_from_delta(0.003), 60.0);
        assert_eq!(hex_score_from_delta(0.01), 67.2);
        assert_eq!(hex_score_from_delta(0.03), 77.8);
        assert_eq!(hex_score_from_delta(-0.02), 46.4);
        assert_eq!(hex_score_from_delta(0.30), 99.0);
        assert_eq!(hex_score_from_delta(-0.30), 30.0);
    }

    #[test]
    fn smoothing_pulls_small_samples_to_baseline() {
        // 5 wins in 6 games on a 44% hero: raw +39 pp, smoothed under +1 pp.
        let d = smoothed_delta(5, 6, 0.44, SMOOTHING_GAMES);
        assert!(d > 0.0 && d < 0.01, "{d}");
        // Large samples barely move.
        let d = smoothed_delta(60_000, 100_000, 0.5, SMOOTHING_GAMES);
        assert!((d - 0.0997).abs() < 0.001, "{d}");
        assert_eq!(smoothed_delta(0, 0, 0.5, SMOOTHING_GAMES), 0.0);
    }

    #[test]
    fn tier_thresholds() {
        assert_eq!(get_tier_meta(85.0).tier, "hang");
        assert_eq!(get_tier_meta(84.9).tier, "top");
        assert_eq!(get_tier_meta(73.0).tier, "top");
        assert_eq!(get_tier_meta(63.0).tier, "elite");
        assert_eq!(get_tier_meta(60.0).tier, "npc");
        assert_eq!(get_tier_meta(47.9).tier, "trap");
    }
}
