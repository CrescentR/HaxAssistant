#!/usr/bin/env python3
"""Repair and enrich bundled Patch 16.23 data files using official Riot DDragon metadata.

Fixes:
1. data/champions.json:
   - True per-match pick_rate (games / (total_hero_games / 10)) instead of 1/10 slot share.
   - Authoritative Riot DDragon 16.23.1 roles (fixes Fiora/Olaf/Master Yi garbage tags).
   - Adds official `ddragon_key` (e.g. "Yasuo", "Kindred") for splash art and portrait URLs.
   - Enriches `search_terms` with title, short CN name, English key, and numeric ID.
2. data/item_prices_v1.json & data/item_names.json:
   - Backfills all missing Patch 16.23 items (including 123430, 124011, 126697, 3042) with real
     gold costs and component recipes from DDragon 16.23.1 item.json.
3. data/hero_formula_items.json:
   - Selects reliability-weighted best mainstream build route from alternatives (fixes low-WR
     trap defaults like AP Ashe 42.3% -> ADC Ashe 48.2% and Urgot 47.0% -> 50.1%).
   - Aligns mismatched/empty starterItems to match the chosen core damage profile (AP/AD/Tank).
   - Populates full `byAlias` across every champion's short name, title, English key, and ID.
4. data/manifest.json:
   - Refreshes SHA-256 hashes and core_payload_hash via scripts/sync_hexdata.py.
"""
from __future__ import annotations

import importlib.util
import json
import math
import urllib.request
from pathlib import Path
from typing import Any, Dict, List

ROOT = Path(__file__).resolve().parent.parent
DATA_DIR = ROOT / "data"
DDRAGON_VER = "16.23.1"

ROLE_MAP = {
    "Fighter": "战士",
    "Mage": "法师",
    "Marksman": "射手",
    "Assassin": "刺客",
    "Tank": "坦克",
    "Support": "辅助",
}


def fetch_json(url: str) -> Dict[str, Any]:
    req = urllib.request.Request(url, headers={"User-Agent": "HaxAssistant-data-repair"})
    with urllib.request.urlopen(req, timeout=30) as resp:
        return json.loads(resp.read().decode("utf-8"))


def save_json(path: Path, obj: Any) -> None:
    tmp = path.with_suffix(path.suffix + ".tmp")
    tmp.write_text(json.dumps(obj, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    tmp.replace(path)


def select_best_route(alts: List[Dict[str, Any]], baseline_wr: float) -> Dict[str, Any] | None:
    if not alts:
        return None
    max_games = max(int(a.get("games", 0)) for a in alts)
    viable = [a for a in alts if int(a.get("games", 0)) >= max(1500, int(max_games * 0.12))]
    pool = viable or alts

    def score(a: Dict[str, Any]) -> float:
        g = max(1, int(a.get("games", 0)))
        wr = float(a.get("winRate", baseline_wr))
        shrunk = (wr * g + baseline_wr * 600.0) / (g + 600.0)
        pop_bonus = 0.012 * math.log10(1.0 + g / 5000.0)
        return shrunk + pop_bonus

    return max(pool, key=score)


def main() -> None:
    print(f"Fetching DDragon {DDRAGON_VER} champion.json and item.json ...")
    dd_champs = fetch_json(f"https://ddragon.leagueoflegends.com/cdn/{DDRAGON_VER}/data/zh_CN/champion.json")["data"]
    dd_items = fetch_json(f"https://ddragon.leagueoflegends.com/cdn/{DDRAGON_VER}/data/zh_CN/item.json")["data"]

    champ_by_id = {str(v["key"]): v for v in dd_champs.values()}

    # 1. Repair data/champions.json
    champions_path = DATA_DIR / "champions.json"
    champions = json.loads(champions_path.read_text(encoding="utf-8"))
    postmatch = json.loads((DATA_DIR / "postmatch.json").read_text(encoding="utf-8"))
    total_hero_games = sum(int(c.get("games", 0)) for c in champions)
    total_matches = max(1.0, total_hero_games / 10.0)

    fixed_roles = 0
    for c in champions:
        hid = str(c["id"])
        games = int(c.get("games", 0))
        c["pick_rate"] = round(min(1.0, games / total_matches), 6)

        dd = champ_by_id.get(hid)
        if dd:
            dd_key = dd["id"]          # e.g. "Yasuo", "Kindred", "MonkeyKing"
            cn_title = dd["name"]      # e.g. "疾风剑豪"
            cn_short = dd["title"]     # e.g. "亚索"
            official_roles = [ROLE_MAP[t] for t in dd.get("tags", []) if t in ROLE_MAP]
            if official_roles and c.get("roles") != official_roles:
                c["roles"] = official_roles
                fixed_roles += 1
            c["ddragon_key"] = dd_key
            existing_terms = c.get("search_terms") or []
            merged_terms = list(dict.fromkeys([
                c["hero"],
                cn_title,
                cn_short,
                dd_key,
                dd_key.lower(),
                hid,
                *existing_terms,
            ]))
            c["search_terms"] = [t for t in merged_terms if t]

        pm = postmatch.get(hid)
        if isinstance(pm, dict):
            if pm.get("damagePerMinute") is not None:
                c["avg_damage"] = round(float(pm["damagePerMinute"]) * 15.0, 1)
            if pm.get("takenPerMinute") is not None:
                c["avg_damage_taken"] = round(float(pm["takenPerMinute"]) * 15.0, 1)
            if pm.get("healPerMinute") is not None:
                c["avg_heal_shield"] = round(float(pm["healPerMinute"]) * 15.0, 1)

    save_json(champions_path, champions)
    print(f"Updated champions.json: {len(champions)} heroes, repaired roles on {fixed_roles} heroes, fixed 10x pick_rate.")

    # 2. Repair data/item_prices_v1.json and data/item_names.json
    prices_path = DATA_DIR / "item_prices_v1.json"
    prices_doc = json.loads(prices_path.read_text(encoding="utf-8"))
    prices_map = prices_doc.setdefault("items", {})
    names_path = DATA_DIR / "item_names.json"
    item_names = json.loads(names_path.read_text(encoding="utf-8"))

    added_prices = 0
    for iid, info in dd_items.items():
        name = info.get("name", "")
        gold = info.get("gold") or {}
        total = int(gold.get("total", 0))
        base = int(gold.get("base", 0))
        comp = [str(x) for x in (info.get("from") or [])]
        if iid == "3042" and not comp:
            # Muramana transforms from Manamune (3004)
            comp = ["3004"]
            base = 0
            total = 2900
        if name:
            item_names[iid] = name
        if total > 0:
            if iid not in prices_map:
                added_prices += 1
            prices_map[iid] = {
                "name": name or prices_map.get(iid, {}).get("name", iid),
                "total": total,
                "base": base,
                "from": comp,
            }
    prices_doc["patch"] = DDRAGON_VER
    save_json(prices_path, prices_doc)
    save_json(names_path, item_names)
    print(f"Updated item_prices_v1.json (+{added_prices} items) and item_names.json ({len(item_names)} total).")

    # 3. Repair data/hero_formula_items.json
    formula_path = DATA_DIR / "hero_formula_items.json"
    formula = json.loads(formula_path.read_text(encoding="utf-8"))

    def is_ap_item(iid: str) -> bool:
        return "SpellDamage" in dd_items.get(str(iid), {}).get("tags", [])

    def is_ad_item(iid: str) -> bool:
        tags = set(dd_items.get(str(iid), {}).get("tags", []))
        return bool({"Damage", "CriticalStrike", "AttackSpeed"} & tags) and "SpellDamage" not in tags

    def is_tank_item(iid: str) -> bool:
        tags = set(dd_items.get(str(iid), {}).get("tags", []))
        return bool({"Health", "Armor", "SpellBlock"} & tags) and not is_ap_item(iid) and not is_ad_item(iid)

    champ_wr_by_id = {str(c["id"]): float(c.get("win_rate", 0.5)) for c in champions}
    route_upgrades = 0
    starter_fixes = 0

    for entry in formula.get("items", []):
        hid = str(entry["heroId"])
        base_wr = champ_wr_by_id.get(hid, 0.5)
        alts = entry.get("alternatives") or []
        best = select_best_route(alts, base_wr)
        if best and alts:
            old_ids = [str(x["id"]) for x in entry.get("coreItems", [])[:3]]
            new_ids = [str(x["id"]) for x in best.get("items", [])]
            if new_ids and new_ids != old_ids:
                # Preserve item stats where available from existing coreItems/alternatives
                existing_meta = {str(x["id"]): x for x in entry.get("coreItems", [])}
                new_core = []
                for it in best["items"]:
                    sid = str(it["id"])
                    if sid in existing_meta:
                        new_core.append(existing_meta[sid])
                    else:
                        new_core.append({"id": sid, "name": item_names.get(sid, it.get("name", sid))})
                # Keep a 4th item not in the first 3 that matches the chosen route's damage profile.
                route_ap = sum(1 for x in new_core if is_ap_item(str(x["id"])))
                route_ad = sum(1 for x in new_core if is_ad_item(str(x["id"])))

                def fits_route(iid: str) -> bool:
                    if route_ad >= 2 and is_ap_item(iid) and not is_ad_item(iid):
                        return False
                    if route_ap >= 2 and is_ad_item(iid) and not is_ap_item(iid):
                        return False
                    return True

                seen = {str(x["id"]) for x in new_core}
                for extra in entry.get("coreItems", []):
                    if len(new_core) >= 4:
                        break
                    sid = str(extra["id"])
                    if sid not in seen and fits_route(sid):
                        new_core.append(extra)
                        seen.add(sid)
                if len(new_core) < 4:
                    for a in alts:
                        for it in a.get("items", []):
                            sid = str(it["id"])
                            if sid not in seen and fits_route(sid):
                                new_core.append({"id": sid, "name": item_names.get(sid, it.get("name", sid))})
                                seen.add(sid)
                                break
                        if len(new_core) >= 4:
                            break
                if len(new_core) < 4:
                    # Fallback to hero's own penetration/defensive counter option if matching profile
                    for opt_key in ("penetration", "antiHeal", "armor", "magicResist"):
                        opt = (entry.get("counterOptions") or {}).get(opt_key)
                        if opt and str(opt["id"]) not in seen and fits_route(str(opt["id"])):
                            new_core.append(opt)
                            seen.add(str(opt["id"]))
                            break
                if len(new_core) < 4:
                    fallback_id = "3089" if route_ap >= 2 else ("3036" if route_ad >= 2 else "3083")
                    if fallback_id not in seen:
                        new_core.append({"id": fallback_id, "name": item_names.get(fallback_id, fallback_id)})
                entry["coreItems"] = new_core[:4]
                entry["coreBuildGames"] = best.get("games", entry.get("coreBuildGames", 0))
                entry["coreBuildWinRate"] = best.get("winRate", entry.get("coreBuildWinRate", 0.0))
                route_upgrades += 1

        # Clean up any 4th core item whose damage profile clashes with the first 3 items
        core_list = entry.get("coreItems") or []
        if len(core_list) >= 4:
            first3 = core_list[:3]
            f3_ap = sum(1 for x in first3 if is_ap_item(str(x["id"])))
            f3_ad = sum(1 for x in first3 if is_ad_item(str(x["id"])))
            fourth_id = str(core_list[3]["id"])
            clashes = (f3_ad >= 2 and is_ap_item(fourth_id) and not is_ad_item(fourth_id)) or (
                f3_ap >= 2 and is_ad_item(fourth_id) and not is_ap_item(fourth_id)
            )
            if clashes:
                seen3 = {str(x["id"]) for x in first3}
                replacement = None
                for opt_key in ("penetration", "antiHeal", "armor", "magicResist"):
                    opt = (entry.get("counterOptions") or {}).get(opt_key)
                    if not opt or str(opt["id"]) in seen3:
                        continue
                    oid = str(opt["id"])
                    if (f3_ad >= 2 and is_ap_item(oid) and not is_ad_item(oid)) or (
                        f3_ap >= 2 and is_ad_item(oid) and not is_ap_item(oid)
                    ):
                        continue
                    replacement = opt
                    break
                if replacement is None:
                    fid = "3089" if f3_ap >= 2 else "3036"
                    if fid in seen3:
                        fid = "3157" if f3_ap >= 2 else "3072"
                    replacement = {"id": fid, "name": item_names.get(fid, fid)}
                entry["coreItems"][3] = replacement

        # Fix starterItems alignment with chosen coreItems
        core3 = entry.get("coreItems", [])[:3]
        core_ap = sum(1 for x in core3 if is_ap_item(str(x["id"])))
        core_ad = sum(1 for x in core3 if is_ad_item(str(x["id"])))
        core_tank = sum(1 for x in core3 if is_tank_item(str(x["id"])))
        st = entry.get("starterItems") or []
        st_ap = sum(1 for x in st if is_ap_item(str(x["id"])))
        st_ad = sum(1 for x in st if is_ad_item(str(x["id"])))

        needs_fix = (
            not st
            or (core_ap >= 2 and st_ad > 0 and st_ap == 0)
            or (core_ad >= 2 and st_ap > 0 and st_ad == 0)
        )
        if needs_fix:
            if core_ap >= 2:
                entry["starterItems"] = [
                    {"id": "3112", "name": item_names.get("3112", "守护者法球")},
                    {"id": "1052", "name": item_names.get("1052", "增幅典籍")},
                ]
            elif core_tank >= 2:
                entry["starterItems"] = [
                    {"id": "2051", "name": item_names.get("2051", "守护者号角")},
                    {"id": "1028", "name": item_names.get("1028", "红水晶")},
                ]
            else:
                entry["starterItems"] = [
                    {"id": "3184", "name": item_names.get("3184", "守护者战锤")},
                    {"id": "1036", "name": item_names.get("1036", "长剑")},
                ]
            starter_fixes += 1

    by_id = {str(e["heroId"]): e for e in formula["items"]}
    by_name = {e["heroName"]: e for e in formula["items"]}
    by_alias: Dict[str, Any] = {}
    for c in champions:
        e = by_id.get(str(c["id"]))
        if not e:
            continue
        for term in c.get("search_terms") or []:
            if term and term not in by_name:
                by_alias[term] = e
    formula["byHeroId"] = by_id
    formula["byHeroName"] = by_name
    formula["byAlias"] = by_alias
    save_json(formula_path, formula)
    print(
        f"Updated hero_formula_items.json: upgraded {route_upgrades} routes, aligned {starter_fixes} starters, "
        f"indexed {len(by_alias)} aliases."
    )

    # 4. Refresh manifest.json SHA-256 hashes
    spec = importlib.util.spec_from_file_location("sync_hexdata", ROOT / "scripts" / "sync_hexdata.py")
    assert spec and spec.loader
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    mod.update_manifest()
    print("Refreshed data/manifest.json hashes.")


if __name__ == "__main__":
    main()
