//! `dow4-inject gm fit`: turns the GAMEMASTER match recordings (runtime/gm/*.jsonl, written by
//! the reader's gmrecord.rs) into runtime/gm/model.txt, which the reader loads at battle start.
//! Out of process on purpose: no database or heavy work inside the game.
//!
//! Every match with a recorded outcome and a known mode is learned from, in its own MODE:
//! `skirmish`, or `mission:<scenario identifier>` for campaign missions (each mission learns only
//! for itself and is never used in skirmish or another mission). Files from before the mode was
//! recorded are skipped; quits count as neither win nor loss.
//!
//! model.txt (tab separated):
//!   unit    <mode> <our faction> <enemy key|*> <unit identifier> <n> <x> <mult>
//!     n = squads produced; x = mean survival relative to that match's army (lost/produced per
//!     type from the game's statistics), x1.1 in wins / x0.9 in losses; mult = Bayesian shrinkage
//!     (n x + K) / (n + K), clamped [0.6, 1.6]. The reader adds an exploration bonus that shrinks
//!     with n, so untried or rarely tried units still get tried and the choice converges.
//!   prior   <mode> <our faction> <enemy key> <minute> <light> <heavy> <vehicle> <n>
//!     enemy HP share per armour class at that minute (average over matches)
//!   profile <mode> <our faction> <enemy key> <profile> <wins> <losses>
//!     strategy profile results, for Thompson sampling in the reader (only matches in which
//!     GAMEMASTER was in control count: otherwise the profile changed nothing)

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use serde_json::Value;

const K: f64 = 6.0;
const MULT_MIN: f64 = 0.6;
const MULT_MAX: f64 = 1.6;

#[derive(Default, Debug, Clone, PartialEq)]
pub struct MatchSummary {
    pub faction: String,
    pub enemy_key: String,
    pub skirmish: bool,
    /// "skirmish", "mission:<scenario>", or None when the recording predates the mode fields.
    pub mode: Option<String>,
    pub verdict: Option<String>,
    /// unit identifier -> (produced, lost)
    pub units: BTreeMap<String, (f64, f64)>,
    /// minute -> enemy HP per class (light, heavy, vehicle)
    pub enemy_hp: BTreeMap<i64, [f64; 3]>,
    pub profile: Option<String>,
    /// Samples with GAMEMASTER in control / all samples.
    pub gm_samples: (u32, u32),
}

/// Summarise one recording (all its lines).
pub fn summarise(text: &str) -> Option<MatchSummary> {
    let mut m = MatchSummary::default();
    let mut slot = None;
    let mut last_ident: Option<Value> = None;
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        match v["t"].as_str() {
            Some("match") => {
                m.faction = v["faction"].as_str().unwrap_or("").to_string();
                slot = v["slot"].as_i64();
                m.skirmish = v["skirmish"].as_bool().unwrap_or(false);
                m.mode = match (v["track"].as_str(), v["skirmish"].as_bool(), v["scenario"].as_str()) {
                    // Recorded with the match kind: the recorder's own track (matchkind.rs).
                    (Some(t), _, _) if !t.is_empty() => Some(t.to_string()),
                    // Before the match kind was stored: ScenarioModes bit 2 (Multiplayer) marks a
                    // networked match (inferred: the one networked skirmish seen read 11).
                    (_, Some(true), _) if v["scenario_modes"].as_i64().is_some_and(|x| x >= 0 && x & 2 != 0) => Some("networked".into()),
                    (_, Some(true), _) => Some("skirmish".into()),
                    (_, Some(false), Some(sc)) if !sc.is_empty() => Some(format!("mission:{sc}")),
                    _ => None,
                };
                let mut foes: Vec<String> =
                    v["enemies"].as_array().map(|a| a.iter().filter_map(|e| e["faction"].as_str().map(str::to_string)).collect()).unwrap_or_default();
                foes.sort();
                m.enemy_key = foes.join("+");
            }
            Some("sample") => {
                if v["ident"].is_array() {
                    last_ident = Some(v["ident"].clone());
                }
                if let (Some(tick), Some(hp)) = (v["tick"].as_i64(), v["enemy_hp"].as_array()) {
                    let minute = tick / 19 / 60;
                    let h = |i: usize| hp.get(i).and_then(Value::as_f64).unwrap_or(0.0);
                    m.enemy_hp.insert(minute, [h(0), h(1), h(2)]);
                }
                if let Some(p) = v["profile"].as_str().filter(|p| !p.is_empty()) {
                    m.profile = Some(p.to_string());
                }
                m.gm_samples.1 += 1;
                if v["gm"].as_bool() == Some(true) {
                    m.gm_samples.0 += 1;
                }
            }
            Some("outcome") => m.verdict = v["verdict"].as_str().map(str::to_string),
            _ => {}
        }
    }
    let slot = slot?;
    if let Some(Value::Array(rows)) = last_ident {
        for r in rows {
            let (Some(t), Some(s), Some(id), Some(val)) = (r[0].as_i64(), r[1].as_i64(), r[2].as_str(), r[3].as_f64()) else { continue };
            if s != slot || !id.starts_with("unit_") {
                continue;
            }
            let e = m.units.entry(id.to_string()).or_default();
            match t {
                0 => e.0 += val,
                1 => e.1 += val,
                _ => {}
            }
        }
    }
    Some(m)
}

/// Per-unit (x, n) contributions of one match: survival relative to the match's mean.
pub fn unit_scores(m: &MatchSummary) -> Vec<(String, f64, f64)> {
    let rows: Vec<(&String, f64, f64)> =
        m.units.iter().filter(|(_, (p, _))| *p > 0.0).map(|(id, (p, l))| (id, *p, (1.0 - l / p).clamp(0.0, 1.0))).collect();
    let tp: f64 = rows.iter().map(|r| r.1).sum();
    if tp <= 0.0 {
        return Vec::new();
    }
    let mean = rows.iter().map(|r| r.1 * r.2).sum::<f64>() / tp;
    let outcome = match m.verdict.as_deref() {
        Some("win") => 1.1,
        Some("loss") => 0.9,
        _ => 1.0,
    };
    rows.into_iter()
        .map(|(id, p, s)| {
            // Everyone died: nobody survived better than anyone else.
            let rel = if mean > 0.0 { s / mean } else { 1.0 };
            (id.clone(), rel * outcome, p)
        })
        .collect()
}

pub fn shrink(n: f64, x: f64) -> f64 {
    ((n * x + K) / (n + K)).clamp(MULT_MIN, MULT_MAX)
}

/// Fit every usable recording in `dir` and write `dir/model.txt`. Returns a readable report.
pub fn fit(dir: &Path) -> Result<String, String> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "jsonl"))
        .collect();
    files.sort();
    let mut report = String::new();
    // (mode, faction, enemy key, unit) -> (sum n*x, sum n)
    let mut units: BTreeMap<(String, String, String, String), (f64, f64)> = BTreeMap::new();
    // (mode, faction, enemy key, minute) -> (sum shares, count)
    let mut priors: BTreeMap<(String, String, String, i64), ([f64; 3], f64)> = BTreeMap::new();
    // (mode, faction, enemy key, profile) -> (wins, losses)
    let mut profiles: BTreeMap<(String, String, String, String), (u32, u32)> = BTreeMap::new();
    let (mut used, mut skipped) = (0, 0);
    for f in &files {
        let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let text = std::fs::read_to_string(f).unwrap_or_default();
        let Some(m) = summarise(&text) else {
            skipped += 1;
            let _ = writeln!(report, "skip {name}: no match header");
            continue;
        };
        let Some(mode) = m.mode.clone() else {
            skipped += 1;
            let _ = writeln!(report, "skip {name}: recorded before the mode (skirmish/mission) was stored");
            continue;
        };
        if !matches!(m.verdict.as_deref(), Some("win" | "loss" | "draw")) {
            skipped += 1;
            let _ = writeln!(report, "skip {name}: no win/loss/draw outcome");
            continue;
        }
        used += 1;
        let _ = writeln!(report, "use  {name}: [{mode}] {} vs {} -> {}", m.faction, m.enemy_key, m.verdict.as_deref().unwrap_or("?"));
        for (id, x, n) in unit_scores(&m) {
            for key in [m.enemy_key.clone(), "*".to_string()] {
                let e = units.entry((mode.clone(), m.faction.clone(), key, id.clone())).or_default();
                e.0 += n * x;
                e.1 += n;
            }
        }
        for (minute, hp) in &m.enemy_hp {
            let t: f64 = hp.iter().sum();
            if t <= 0.0 {
                continue;
            }
            let e = priors.entry((mode.clone(), m.faction.clone(), m.enemy_key.clone(), *minute)).or_default();
            for i in 0..3 {
                e.0[i] += hp[i] / t;
            }
            e.1 += 1.0;
        }
        // A profile only counts if GAMEMASTER steered most of the match.
        if let Some(pf) = m.profile.as_ref().filter(|_| m.gm_samples.1 > 0 && m.gm_samples.0 * 2 >= m.gm_samples.1) {
            let e = profiles.entry((mode.clone(), m.faction.clone(), m.enemy_key.clone(), pf.clone())).or_default();
            match m.verdict.as_deref() {
                Some("win") => e.0 += 1,
                Some("loss") => e.1 += 1,
                _ => {}
            }
        }
    }
    let mut out = String::from("# GAMEMASTER model, written by `dow4-inject gm fit`\n");
    for ((mode, fac, key, id), (sx, n)) in &units {
        let x = if *n > 0.0 { sx / n } else { 1.0 };
        let _ = writeln!(out, "unit\t{mode}\t{fac}\t{key}\t{id}\t{n:.0}\t{x:.3}\t{:.3}", shrink(*n, x));
    }
    for ((mode, fac, key, minute), (s, c)) in &priors {
        let _ = writeln!(out, "prior\t{mode}\t{fac}\t{key}\t{minute}\t{:.3}\t{:.3}\t{:.3}\t{c:.0}", s[0] / c, s[1] / c, s[2] / c);
    }
    for ((mode, fac, key, pf), (w, l)) in &profiles {
        let _ = writeln!(out, "profile\t{mode}\t{fac}\t{key}\t{pf}\t{w}\t{l}");
    }
    std::fs::write(dir.join("model.txt"), &out).map_err(|e| e.to_string())?;
    let _ = writeln!(report, "\n{used} match(es) used, {skipped} skipped -> {}\n", dir.join("model.txt").display());
    report.push_str(&out);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MATCH: &str = r#"{"t":"match","slot":1,"faction":"Ork","skirmish":true,"scenario":"map1","enemies":[{"faction":"SpaceMarine"},{"faction":"AdeptusMechanicus"}]}
{"t":"sample","tick":1140,"enemy_hp":[100,0,300,0],"profile":"quality","gm":true,"ident":[[0,1,"unit_a",10],[1,1,"unit_a",5],[0,1,"unit_b",10],[1,1,"unit_b",0],[0,2,"unit_x",3],[0,1,"bdg_hq",1]]}
{"t":"outcome","verdict":"win"}"#;

    #[test]
    fn summarise_reads_our_slot_only() {
        let m = summarise(MATCH).unwrap();
        assert_eq!(m.faction, "Ork");
        assert_eq!(m.enemy_key, "AdeptusMechanicus+SpaceMarine");
        assert!(m.skirmish);
        assert_eq!(m.verdict.as_deref(), Some("win"));
        assert_eq!(m.units.len(), 2, "slot 2 units and buildings are not ours");
        assert_eq!(m.units["unit_a"], (10.0, 5.0));
        assert_eq!(m.enemy_hp[&1], [100.0, 0.0, 300.0]);
        assert_eq!(m.profile.as_deref(), Some("quality"));
    }

    #[test]
    fn survival_relative_to_army_and_outcome() {
        let m = summarise(MATCH).unwrap();
        let s = unit_scores(&m);
        // survival a 0.5, b 1.0, mean 0.75; win x1.1
        let a = s.iter().find(|x| x.0 == "unit_a").unwrap();
        let b = s.iter().find(|x| x.0 == "unit_b").unwrap();
        assert!((a.1 - 0.5 / 0.75 * 1.1).abs() < 1e-9);
        assert!((b.1 - 1.0 / 0.75 * 1.1).abs() < 1e-9);
    }

    #[test]
    fn shrinkage_pulls_small_samples_to_one_and_clamps() {
        assert!((shrink(0.0, 3.0) - 1.0).abs() < 1e-9);
        assert!(shrink(6.0, 1.4) > 1.0 && shrink(6.0, 1.4) < 1.4);
        assert_eq!(shrink(1000.0, 5.0), MULT_MAX);
        assert_eq!(shrink(1000.0, 0.0), MULT_MIN);
    }

    #[test]
    fn networked_matches_are_their_own_track() {
        let tagged = MATCH.replace("\"skirmish\":true,", "\"skirmish\":true,\"track\":\"networked\",");
        assert_eq!(summarise(&tagged).unwrap().mode.as_deref(), Some("networked"));
        // Recorded before the match kind was stored: ScenarioModes 11 (Singleplayer+Multiplayer+Skirmish).
        let old = MATCH.replace("\"skirmish\":true,", "\"skirmish\":true,\"scenario_modes\":11,");
        assert_eq!(summarise(&old).unwrap().mode.as_deref(), Some("networked"));
        let local = MATCH.replace("\"skirmish\":true,", "\"skirmish\":true,\"scenario_modes\":9,");
        assert_eq!(summarise(&local).unwrap().mode.as_deref(), Some("skirmish"));
        // The recorder's own track wins over the inference.
        let tagged_local = MATCH.replace("\"skirmish\":true,", "\"skirmish\":true,\"scenario_modes\":11,\"track\":\"skirmish\",");
        assert_eq!(summarise(&tagged_local).unwrap().mode.as_deref(), Some("skirmish"));
    }

    #[test]
    fn missions_learn_on_their_own_track() {
        let dir = std::env::temp_dir().join(format!("gmfit_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("1_skirmish.jsonl"), MATCH).unwrap();
        std::fs::write(dir.join("2_mission.jsonl"), MATCH.replace("\"skirmish\":true", "\"skirmish\":false").replace("map1", "c02m01_TheSignal")).unwrap();
        std::fs::write(dir.join("3_old.jsonl"), MATCH.replace("\"skirmish\":true,", "")).unwrap();
        std::fs::write(dir.join("4_nogm.jsonl"), MATCH.replace("\"gm\":true", "\"gm\":false")).unwrap();
        let r = fit(&dir).unwrap();
        assert!(r.contains("3 match(es) used, 1 skipped"), "{r}");
        let model = std::fs::read_to_string(dir.join("model.txt")).unwrap();
        assert!(model.contains("unit\tskirmish\tOrk\t*\tunit_a\t20"), "{model}");
        assert!(model.contains("unit\tmission:c02m01_TheSignal\tOrk\t*\tunit_a\t10"), "{model}");
        // Only the match with GAMEMASTER in control counts for the profile.
        assert!(model.contains("profile\tskirmish\tOrk\tAdeptusMechanicus+SpaceMarine\tquality\t1\t0"), "{model}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
