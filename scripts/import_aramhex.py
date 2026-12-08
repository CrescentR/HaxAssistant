#!/usr/bin/env python3
"""Import ARAM: Mayhem statistics from AramHex into data/.

Source: https://github.com/czgreat/aramhex-data (CC BY-NC 4.0, attribution required,
non-commercial use only). Every downloaded file is checked against the SHA-256 listed
in the release's latest.json before anything is written.

Writes (and owns) these files:
  champions.json          hero games / wins / win rate / pick rate / HexScore
  augments_full.json      augment catalog with cross-hero aggregate stats
  hero_augment_stats.json hero x augment rows (real counts only)
  hero_augment_trios.json emptied: AramHex publishes no three-augment combinations
  hero_synergies_counters.json emptied: no published hero-pair (teammate / opponent) results
  hero_formula_items.json core items, boots and counter-item options from item statistics
  postmatch.json          per-hero enemy-counter inputs (damage split, healer / tank flags)
  runtime_meta.json       patch, snapshot time, sample size, source attribution
  manifest.json           version, report date and file hashes refreshed for the files above

Usage:
  python3 scripts/import_aramhex.py              # latest published release
  python3 scripts/import_aramhex.py --seq 24     # pinned release tag data-v24
  python3 scripts/import_aramhex.py --source-dir DIR   # offline, DIR holds latest.json + files
"""
from __future__ import annotations

import argparse
import hashlib
import json
import math
import sys
import urllib.request
from pathlib import Path
from typing import Any, Dict, List, Optional

ROOT = Path(__file__).resolve().parent.parent
DATA_DIR = ROOT / "data"
REPO = "czgreat/aramhex-data"
RAW_BASE = f"https://raw.githubusercontent.com/{REPO}"
ATTRIBUTION = f"数据来源：AramHex（github.com/{REPO}），CC BY-NC 4.0"

REQUIRED_FILES = ["meta.json", "heroes.json", "hero_augments.json", "augments.json"]
OPTIONAL_FILES = ["hero_augment_items.json"]
ITEM_FILES = ["core_builds.json", "hero_items.json", "equipment_recommendation_heroes.json",
              "hero_item_holdings.json", "equipment_heroes.json", "item_metadata.json"]

RARITY_LABELS = {"silver": "白银", "gold": "黄金", "prismatic": "棱彩"}

# --- Scoring. Keep in sync with crates/shared-types/src/hex_score.rs and
# --- apps/desktop/src/utils/hexScore.ts (all three share the same test vectors).
SMOOTHING_GAMES = 300  # AramHex recommends (wins + base*k) / (games + k) with k ~ 300
MIN_GAMES = 20  # below this a row is shown as "暂无数据" instead of a score


def smoothed_delta(wins: int, games: int, baseline: float, k: float = SMOOTHING_GAMES) -> float:
    """Win-rate difference from the baseline after shrinking toward the baseline."""
    if games <= 0:
        return 0.0
    return (wins + baseline * k) / (games + k) - baseline


def hex_score(delta: float) -> float:
    """Map a win-rate difference (probability units) to HexScore; 60 is neutral."""
    dpp = delta * 100.0
    x = abs(dpp) - 0.35
    if x <= 0:
        score = 60.0
    else:
        mag = 28.0 * math.log10(1.0 + x / 0.8)
        score = 60.0 + (mag if dpp > 0 else -mag)
    return round(min(99.0, max(30.0, score)), 1)


TIERS = [
    (85.0, "hang", "夯", "#c41e3a"),
    (73.0, "top", "顶级", "#b4520c"),
    (63.0, "elite", "人上人", "#7d6020"),
    (48.0, "npc", "NPC", "#5a7a8a"),
    (-1.0, "trap", "拉完了", "#7a3aa8"),
]


def tier_meta(score: float) -> Dict[str, str]:
    for threshold, tier, label, color in TIERS:
        if score >= threshold:
            return {"hex_tier": tier, "hex_label": label, "hex_tier_color": color}
    raise AssertionError("unreachable")


# --- Source acquisition -------------------------------------------------------


def http_get(url: str) -> bytes:
    req = urllib.request.Request(url, headers={"User-Agent": "HaxAssistant-data-import"})
    with urllib.request.urlopen(req, timeout=60) as resp:
        return resp.read()


def load_release(seq: Optional[int], source_dir: Optional[Path]) -> Dict[str, Any]:
    """Return {"latest": manifest, "files": {name: bytes}} with every file hash-verified."""
    if source_dir:
        latest_bytes = (source_dir / "latest.json").read_bytes()
    else:
        ref = f"data-v{seq}" if seq is not None else "main"
        latest_bytes = http_get(f"{RAW_BASE}/{ref}/latest.json")
    latest = json.loads(latest_bytes)
    if latest.get("mode") != "normal":
        raise SystemExit(f"release mode is {latest.get('mode')!r}, expected 'normal'")
    if seq is not None and latest.get("seq") != seq:
        raise SystemExit(f"latest.json at data-v{seq} reports seq {latest.get('seq')}")

    listed = latest.get("files", {})
    files: Dict[str, bytes] = {}
    for name in REQUIRED_FILES + ITEM_FILES + OPTIONAL_FILES:
        expected = listed.get(name, {}).get("sha256")
        if not expected:
            if name not in OPTIONAL_FILES:
                raise SystemExit(f"{name} is not listed in latest.json")
            continue
        if source_dir:
            body = (source_dir / name).read_bytes()
        else:
            body = http_get(f"{RAW_BASE}/data-v{latest['seq']}/{latest['path']}/{name}")
        actual = hashlib.sha256(body).hexdigest()
        if actual != expected:
            raise SystemExit(f"SHA-256 mismatch for {name}: expected {expected}, got {actual}")
        files[name] = body
    return {"latest": latest, "files": files}


# --- Conversion -----------------------------------------------------------------


def load_existing(name: str, default: Any) -> Any:
    path = DATA_DIR / name
    if not path.exists():
        return default
    return json.loads(path.read_text(encoding="utf-8"))


def save(name: str, obj: Any) -> None:
    path = DATA_DIR / name
    tmp = path.with_suffix(path.suffix + ".tmp")
    tmp.write_text(json.dumps(obj, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    tmp.replace(path)


def build(release: Dict[str, Any]) -> Dict[str, Any]:
    latest = release["latest"]
    src = {k: json.loads(v) for k, v in release["files"].items()}
    meta = src["meta.json"]
    heroes: Dict[str, Any] = src["heroes.json"]
    hero_augments: Dict[str, Dict[str, Any]] = src["hero_augments.json"]
    augments: Dict[str, Any] = src["augments.json"]
    destiny_items: Dict[str, Any] = src.get("hero_augment_items.json", {})
    excluded = {str(k) for k in (meta.get("excluded_augments") or {})}

    # Champions: keep project-only fields (roles, aliases, benchmarks), replace all stats.
    champions = load_existing("champions.json", [])
    # Repair entries whose id belongs to another hero (e.g. Locke stored under Sejuani's 113):
    # trust the official id of the hero whose title matches the entry's names.
    id_by_title = {h["title"]: hid for hid, h in heroes.items()}
    for c in champions:
        names = [c.get("hero"), c.get("full_name")]
        if heroes.get(str(c.get("id")), {}).get("title") in names:
            continue
        match = next((id_by_title[n] for n in names if n in id_by_title), None)
        if match is None:
            continue
        old = str(c.get("id"))
        c["id"] = match
        c["hero"] = heroes[match]["title"]
        terms = [t for t in (c.get("search_terms") or []) if t != old]
        c["search_terms"] = list(dict.fromkeys([heroes[match]["title"], heroes[match]["name"], match, *terms]))
        print(f"  fixed champion id: {names[0]} {old} -> {match} ({heroes[match]['title']})")
    seen_ids = set()
    for c in champions:
        if str(c.get("id")) in seen_ids:
            raise SystemExit(f"duplicate champion id {c.get('id')} in champions.json")
        seen_ids.add(str(c.get("id")))
    by_id = {str(c.get("id")): c for c in champions}
    for hid, h in heroes.items():
        if hid not in by_id:
            entry = {"id": hid, "hero": h["title"], "full_name": h["title"], "roles": [],
                     "search_terms": [h["title"], h["name"], hid]}
            champions.append(entry)
            by_id[hid] = entry
    total_hero_games = sum(h["games"] for h in heroes.values())
    total_matches = max(1.0, total_hero_games / 10.0)
    for c in champions:
        h = heroes.get(str(c.get("id")))
        if h is None:
            raise SystemExit(f"champion {c.get('hero')} ({c.get('id')}) is missing from AramHex heroes.json")
        score = hex_score(smoothed_delta(h["wins"], h["games"], 0.5))
        # AramHex heroes.json pick_rate sums to 1.0 (share of 10 hero slots); convert to per-match
        # appearance rate (games / total_matches, summing to 10.0 across 10 champions per match).
        per_match_pick = round(min(1.0, h["games"] / total_matches), 6)
        c.update({"games": h["games"], "wins": h["wins"], "win_rate": h["win_rate"],
                  "pick_rate": per_match_pick, "hex_score": score, **tier_meta(score)})
        # Remove values that were invented by the old dev-data generator.
        for k in ("kda", "avg_damage", "avg_damage_taken", "avg_heal_shield", "avg_cc_time"):
            c.pop(k, None)
    champions.sort(key=lambda c: int(c["id"]))
    hero_name = {str(c["id"]): c["hero"] for c in champions}

    # Hero x augment rows.
    hero_rows: Dict[str, List[Dict[str, Any]]] = {}
    agg: Dict[str, Dict[str, float]] = {}
    for hid, rows in hero_augments.items():
        h = heroes[hid]
        base = h["wins"] / h["games"]
        out: List[Dict[str, Any]] = []
        for aid, r in rows.items():
            if aid in excluded or aid not in augments:
                continue
            games, wins = int(r["games"]), int(r["wins"])
            if games <= 0:
                continue
            score = hex_score(smoothed_delta(wins, games, base))
            top_items = []
            for it in (destiny_items.get(hid, {}).get(aid, {}) or {}).get("items", []):
                if it.get("games"):
                    top_items.append({"item_id": int(it["item"]) if str(it["item"]).isdigit() else it["item"],
                                      "item_name": it.get("name", ""),
                                      "win_rate": round(it["wins"] / it["games"], 6),
                                      "average_index": 0.0})
            out.append({
                "augment_id": int(aid),
                "augment_name": augments[aid]["name"],
                "rarity": RARITY_LABELS.get(augments[aid].get("rarity"), augments[aid].get("rarity", "")),
                "games": games,
                "wins": wins,
                "win_rate": round(wins / games, 6),
                "hero_win_rate": round(base, 6),
                "delta_win_rate": round(wins / games - base, 6),
                "pick_rate": round(games / h["games"], 6),
                "low_sample": bool(r.get("low_sample")) or games < MIN_GAMES,
                "hex_score": score,
                "top_items": top_items,
            })
            a = agg.setdefault(aid, {"games": 0, "wins": 0, "delta_x_games": 0.0})
            a["games"] += games
            a["wins"] += wins
            a["delta_x_games"] += (wins / games - base) * games
        out.sort(key=lambda row: (-row["hex_score"], -row["games"]))
        hero_rows[hero_name[hid]] = out

    # Augment catalog: keep aliases / english names, replace stats with cross-hero aggregates.
    total_hero_games = sum(h["games"] for h in heroes.values())
    catalog = {str(a.get("augment_id")): a for a in load_existing("augments_full.json", [])}
    for aid, a in augments.items():
        entry = catalog.setdefault(aid, {"id": aid, "augment_id": int(aid), "augment_name": a["name"],
                                         "normalized_name": a["name"], "english_name": "", "icon_url": ""})
        entry["augment_name"] = a["name"]
        entry["rarity"] = RARITY_LABELS.get(a.get("rarity"), a.get("rarity", ""))
        entry["description"] = ""
        entry.pop("tier", None)
    for aid, entry in catalog.items():
        if aid not in augments:
            entry["description"] = ""
            entry.pop("tier", None)
        s = agg.get(aid)
        if s and s["games"] > 0 and aid not in excluded:
            delta = s["delta_x_games"] / s["games"]
            # Shrink the weighted delta the same way as a single hero row.
            shrunk = delta * s["games"] / (s["games"] + SMOOTHING_GAMES)
            score = hex_score(shrunk)
            entry.update({"games": int(s["games"]), "win_rate": round(s["wins"] / s["games"], 6),
                          "pick_rate": round(s["games"] / total_hero_games, 6),
                          "delta_win_rate": round(delta, 6), "hex_score": score, **tier_meta(score)})
        else:
            entry.update({"games": 0, "win_rate": 0.0, "pick_rate": 0.0, "delta_win_rate": 0.0,
                          "hex_score": 0.0, "hex_tier": "insufficient", "hex_label": "暂无数据",
                          "hex_tier_color": "#8a8a8a"})
    augments_full = sorted(catalog.values(), key=lambda a: int(a["augment_id"]))

    runtime_meta = load_existing("runtime_meta.json", {})
    runtime_meta.update({
        "version": latest["patch"],
        "report_date": latest["snapshot_at"][:10],
        "snapshot_at": latest["snapshot_at"],
        "valid_matches": latest.get("matches"),
        "window": latest.get("window"),
        "data_source": {
            "name": "AramHex",
            "repository": f"https://github.com/{REPO}",
            "license": "CC BY-NC 4.0",
            "attribution": ATTRIBUTION,
            "seq": latest["seq"],
            "ref": f"data-v{latest['seq']}",
            "path": latest["path"],
            "mode": latest["mode"],
            "file_sha256": {k: hashlib.sha256(v).hexdigest() for k, v in release["files"].items()},
            "limitations": meta.get("limitations", []),
        },
        "scoring": {
            "method": "smoothed_delta_log_v1",
            "smoothing_games": SMOOTHING_GAMES,
            "min_games": MIN_GAMES,
            "tiers": {t[1]: t[0] for t in TIERS if t[0] >= 0},
        },
    })
    return {
        "hero_formula_items.json": build_items(src, champions, latest["patch"]),
        "postmatch.json": build_counter_profiles(champions),
        "champions.json": champions,
        "augments_full.json": augments_full,
        "hero_augment_stats.json": hero_rows,
        "hero_augment_trios.json": {},
        "hero_synergies_counters.json": {},
        "runtime_meta.json": runtime_meta,
    }


# --- Items -----------------------------------------------------------------------

ARMOR_BOOTS, MR_BOOTS = "3047", "3111"
# Legendary items that apply Grievous Wounds (a game rule, not a statistic).
ANTI_HEAL_IDS = ["3165", "3033", "3075", "6609"]
# Max-health damage items that do not carry a penetration type in the item data.
ANTI_TANK_EXTRA_IDS = ["6653", "3153"]
MIN_ITEM_GAMES = 1000  # an option needs this many holdings on the hero to be suggested...
MIN_ITEM_SHARE = 0.02  # ...and at least this share of the hero's games (AramHex's own 2% floor)
HEALER_TANK_QUANTILE = 0.8  # top 20% of heroes by heal / damage-taken per minute


def item_ref(item_id: str, names: Dict[str, str], stats: Dict[str, Any], baseline: float) -> Dict[str, Any]:
    ref: Dict[str, Any] = {"id": item_id, "name": names.get(item_id, item_id)}
    st = stats.get(item_id)
    if st and st.get("games"):
        ref.update({"games": int(st["games"]), "winRate": round(st["wins"] / st["games"], 6),
                    "delta": round(smoothed_delta(int(st["wins"]), int(st["games"]), baseline), 6)})
    return ref


def most_held(candidates: List[str], holdings: Dict[str, Any], hero_games: int) -> Optional[str]:
    floor = max(MIN_ITEM_GAMES, MIN_ITEM_SHARE * hero_games)
    best = None
    for item_id in candidates:
        st = holdings.get(item_id)
        if not st or st["games"] < floor:
            continue
        if best is None or st["games"] > holdings[best]["games"]:
            best = item_id
    return best


def quantile(values: List[float], q: float) -> float:
    ordered = sorted(values)
    return ordered[min(len(ordered) - 1, int(q * len(ordered)))]


def select_best_core_build(builds: List[Dict[str, Any]], baseline_wr: float) -> Optional[Dict[str, Any]]:
    """Choose the best mainstream viable core route (avoiding low-WR trap builds or tiny outliers)."""
    if not builds:
        return None
    max_games = max(int(b.get("games", 0)) for b in builds)
    viable = [b for b in builds if int(b.get("games", 0)) >= max(1500, int(max_games * 0.12))]
    pool = viable or builds

    def route_score(b: Dict[str, Any]) -> float:
        g = max(1, int(b.get("games", 0)))
        w = int(b.get("wins", round(float(b.get("winRate", baseline_wr)) * g)))
        shrunk_wr = (w + baseline_wr * 600.0) / (g + 600.0)
        pop_bonus = 0.012 * math.log10(1.0 + g / 5000.0)
        return shrunk_wr + pop_bonus

    return max(pool, key=route_score)


def build_items(src: Dict[str, Any], champions: List[Dict[str, Any]], patch: str) -> Dict[str, Any]:
    meta_items: Dict[str, Any] = src["item_metadata.json"]
    names = {k: v.get("name", k) for k, v in meta_items.items()}
    # Six-digit ids are mode-specific variants (e.g. 金铲铲 994403); keep regular shop items only.
    legendary = {k for k, v in meta_items.items()
                 if v.get("category") == "complete_equipment" and len(k) <= 4}
    boots = [k for k, v in meta_items.items() if "Boots" in v.get("types", []) and k != "1001"]
    armor_ids = [k for k in legendary if "Armor" in meta_items[k].get("types", [])]
    mr_ids = [k for k in legendary if {"SpellBlock", "MagicResist"} & set(meta_items[k].get("types", []))]
    pen_ids = [k for k in legendary if {"ArmorPenetration", "MagicPenetration"} & set(meta_items[k].get("types", []))]
    pen_ids += [k for k in ANTI_TANK_EXTRA_IDS if k in legendary]

    core_builds, hero_items = src["core_builds.json"], src["hero_items.json"]
    rec_base, holdings_all = src["equipment_recommendation_heroes.json"], src["hero_item_holdings.json"]
    hold_base = src["equipment_heroes.json"]
    curated = {str(it.get("heroId")): it for it in load_existing("hero_formula_items.json", {}).get("items", [])}

    items_out = []
    for c in champions:
        hid, hname = str(c["id"]), c["hero"]
        if hid not in hold_base:
            continue
        rec_stats, rec_wr = hero_items.get(hid, {}), rec_base[hid]["wins"] / rec_base[hid]["games"]
        holdings, hold_wr = holdings_all.get(hid, {}), hold_base[hid]["wins"] / hold_base[hid]["games"]

        builds = core_builds.get(hid, [])
        chosen_build = select_best_core_build(builds, rec_wr)
        core_ids = list(chosen_build["items"]) if chosen_build else []
        # Fourth item: the hero's most-held finished item outside the core three.
        popular = sorted((k for k in rec_stats if k in legendary and k not in core_ids),
                         key=lambda k: -rec_stats[k]["games"])
        while len(core_ids) < 4 and popular:
            core_ids.append(popular.pop(0))
        core = [item_ref(k, names, rec_stats, rec_wr) for k in core_ids]
        alternatives = [{"items": [item_ref(k, names, {}, 0.0) for k in b["items"]], "games": b["games"],
                         "winRate": round(b["wins"] / b["games"], 6), "pickRate": round(b["pick"], 6)}
                        for b in builds]
        hero_games = hold_base[hid]["games"]
        default_boots = most_held(boots, holdings, hero_games)

        # Options may be core items; the item planner skips duplicates.
        def option(cands: List[str]) -> Optional[Dict[str, Any]]:
            pick = most_held(cands, holdings, hero_games)
            return item_ref(pick, names, holdings, hold_wr) if pick else None

        entry = {
            "heroId": hid,
            "heroName": hname,
            "label": f"AramHex {patch} 统计出装",
            "source": "aramhex",
            "starterItems": curated.get(hid, {}).get("starterItems", []),
            "starterSource": "curated" if hid in curated else "none",
            "coreItems": core,
            "coreBuildGames": chosen_build["games"] if chosen_build else 0,
            "coreBuildWinRate": round(chosen_build["wins"] / chosen_build["games"], 6) if chosen_build else 0.0,
            "alternatives": alternatives,
            "boots": item_ref(default_boots, names, holdings, hold_wr) if default_boots else None,
            "counterOptions": {
                "antiHeal": option(ANTI_HEAL_IDS),
                "armor": option(armor_ids),
                "magicResist": option(mr_ids),
                "penetration": option(pen_ids),
                "armorBoots": item_ref(ARMOR_BOOTS, names, holdings, hold_wr) if ARMOR_BOOTS in holdings else None,
                "mrBoots": item_ref(MR_BOOTS, names, holdings, hold_wr) if MR_BOOTS in holdings else None,
            },
        }
        items_out.append(entry)

    by_id = {e["heroId"]: e for e in items_out}
    by_name = {e["heroName"]: e for e in items_out}
    by_alias = {}
    for c in champions:
        e = by_id.get(str(c["id"]))
        for term in c.get("search_terms") or []:
            if e and term not in by_name:
                by_alias[term] = e
    formula = {
        "artifact": "hexdata-hero-formula-items",
        "schemaVersion": 2,
        "source": "aramhex",
        "sourceStatus": "statistics",
        "patch": patch,
        "note": ("coreItems: AramHex core_builds.json route 1 (top-5% players first) plus the hero's most-held "
                 "finished item; item stats are end-of-game holdings, correlational. starterItems are the old "
                 "curated list (no statistics source)."),
        "items": items_out,
        "byHeroId": by_id,
        "byHeroName": by_name,
        "byAlias": by_alias,
    }
    return formula


def build_counter_profiles(champions: List[Dict[str, Any]]) -> Dict[str, Any]:
    """Per-hero inputs for enemy-counter items, from the bundled 16.19 per-minute datasets."""
    damage = load_existing("augment_matchup_v1.json", {}).get("heroDamage", {})
    bench = load_existing("hero_postgame_benchmarks_v1.json", {}).get("heroes", {})
    q = load_existing("hero_postgame_benchmarks_v1.json", {}).get("method", {}).get("quantiles", [])
    mid = q.index(0.5) if 0.5 in q else None
    heal = {h: b["heal"][mid] for h, b in bench.items() if mid is not None and b.get("heal")}
    taken = {h: b["taken"][mid] for h, b in bench.items() if mid is not None and b.get("taken")}
    heal_cut = quantile(list(heal.values()), HEALER_TANK_QUANTILE) if heal else float("inf")
    taken_cut = quantile(list(taken.values()), HEALER_TANK_QUANTILE) if taken else float("inf")
    out = {}
    for c in champions:
        hid = str(c["id"])
        d = damage.get(hid)
        if not d:
            continue
        out[hid] = {
            "heroId": hid,
            "heroName": c["hero"],
            "damagePerMinute": d.get("damagePerMinute"),
            "physicalShare": d.get("physical"),
            "magicShare": d.get("magic"),
            "healPerMinute": heal.get(hid),
            "takenPerMinute": taken.get(hid),
            "isHealer": hid in heal and heal[hid] >= heal_cut,
            "isTank": hid in taken and taken[hid] >= taken_cut,
            "source": "16.19 augment_matchup_v1 heroDamage + hero_postgame_benchmarks_v1 medians",
        }
    return out


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--seq", type=int, help="pin a published AramHex release (tag data-v<seq>)")
    parser.add_argument("--source-dir", type=Path, help="read latest.json and files from a local directory")
    parser.add_argument("--dry-run", action="store_true", help="validate and summarize without writing")
    args = parser.parse_args()

    release = load_release(args.seq, args.source_dir)
    outputs = build(release)
    latest = release["latest"]
    rows = outputs["hero_augment_stats.json"]
    print(f"AramHex {latest['patch']} seq {latest['seq']} (snapshot {latest['snapshot_at']}), "
          f"{latest.get('matches'):,} valid matches")
    print(f"  {len(outputs['champions.json'])} champions, {len(outputs['augments_full.json'])} augments, "
          f"{sum(len(v) for v in rows.values())} hero-augment rows")
    if args.dry_run:
        return
    for name, obj in outputs.items():
        save(name, obj)
    refresh_manifest(latest, list(outputs))
    print(f"  wrote {', '.join(outputs)} and manifest.json to {DATA_DIR}")


def refresh_manifest(latest: Dict[str, Any], written: List[str]) -> None:
    """Point manifest.json at this release and recompute its file hashes and core hash."""
    manifest = load_existing("manifest.json", {"artifact": "aram-assistant-runtime-data",
                                                "schema_version": "1", "files": []})
    manifest.update({
        "version": latest["patch"],
        "report_date": latest["snapshot_at"][:10],
        "source_name": "aramhex",
        "source_xlsx": f"aramhex://data-v{latest['seq']}/{latest['path']}",
    })
    manifest["files"] = sorted(set(manifest.get("files", [])) | set(written))
    save("manifest.json", manifest)
    # sync_hexdata.update_manifest owns the hash and core_payload_hash format.
    import importlib.util
    spec = importlib.util.spec_from_file_location("sync_hexdata", Path(__file__).with_name("sync_hexdata.py"))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    module.update_manifest()


if __name__ == "__main__":
    sys.exit(main())
