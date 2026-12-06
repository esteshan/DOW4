//! GAMEMASTER recorder (worker thread, read-only). Appends one JSON line per sample to
//! runtime/gm/<start-minute>_<our faction>_vs_<enemy factions>.jsonl, so learning (out of
//! process, `dow4-inject gm fit`) can use every match. Append-only: an eject or crash costs at most
//! one line. Values are the game's own cumulative counters, so a re-inject mid-match loses nothing;
//! a re-inject within ±2 minutes of the same match start continues the same file.
//!   {"t":"match", …}    once per file: our slot/team/faction, every other slot's faction/team/AI
//!   {"t":"sample", …}   every SAMPLE_MS: bank, net req income, army rating per slot, enemy HP per
//!                       armour class, our units by type, Produced/Lost per unit type for all slots,
//!                       per-slot totals, kills by type
//!   {"t":"outcome", …}  once the OutcomeSystem reports GameFinished (win/loss/draw/quit),
//!                       right after one more sample
//! Match kind (matchkind.rs): the match line carries the command handler, human operators,
//! `networked` and the learning `track`. Samples include all slots.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::sync::Mutex;

use crate::log;
use crate::shared::Shared;

const SAMPLE_MS: u64 = 10_000;

#[derive(Default)]
struct State {
    battle: usize,
    file: Option<std::path::PathBuf>,
    last_sample_ms: u64,
    outcome_written: bool,
    lines: u64,
    last_error: String,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

static LAST_STATUS: Mutex<String> = Mutex::new(String::new());

/// One-line status for the page and `gm history`. Never waits on a running pass (the page calls
/// it every frame): falls back to the last line computed.
pub fn status_line() -> String {
    let Ok(g) = STATE.try_lock() else { return LAST_STATUS.lock().map(|s| s.clone()).unwrap_or_default() };
    let line = status_line_of(&g);
    if let Ok(mut l) = LAST_STATUS.lock() {
        *l = line.clone();
    }
    line
}

fn status_line_of(g: &Option<State>) -> String {
    match g.as_ref() {
        Some(s) => format!(
            "recording {} ({} lines this session){}{}",
            s.file.as_ref().and_then(|f| f.file_name()).map(|f| f.to_string_lossy().to_string()).unwrap_or_else(|| "-".into()),
            s.lines,
            if s.outcome_written { ", outcome written" } else { "" },
            if s.last_error.is_empty() { String::new() } else { format!(" | error: {}", s.last_error) }
        ),
        None => "not recording (no battle yet)".into(),
    }
}

fn esc(s: &str) -> String {
    s.chars()
        .flat_map(|c| match c {
            '"' => vec!['\\', '"'],
            '\\' => vec!['\\', '\\'],
            c if (c as u32) < 0x20 => vec![' '],
            c => vec![c],
        })
        .collect()
}

fn num(v: f32) -> String {
    if v.is_finite() { format!("{v:.3}").trim_end_matches('0').trim_end_matches('.').to_string() } else { "null".into() }
}

fn append(path: &std::path::Path, line: &str) -> Result<(), String> {
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(path).map_err(|e| e.to_string())?;
    f.write_all(line.as_bytes()).and_then(|_| f.write_all(b"\n")).map_err(|e| e.to_string())
}

/// Called every ~2 s by the worker while a battle is live.
pub fn tick(sh: &Shared) {
    let Some(p) = sh.player.lock().ok().and_then(|p| p.clone()).filter(|p| p.battle != 0) else { return };
    let Ok(mut g) = STATE.lock() else { return };
    let st = g.get_or_insert_with(State::default);
    if st.battle != p.battle {
        *st = State { battle: p.battle, ..Default::default() };
    }
    let now = crate::shared::now_ms();
    let stats = crate::stats::build_snapshot(sh);
    let our_team: i64 = p.team.trim().parse().unwrap_or(-1);

    // Open (or continue) this match's file.
    if st.file.is_none() {
        if !stats.error.is_empty() || stats.tick < 0 {
            return;
        }
        let enemy = crate::enemy::build_snapshot(sh, p.slot);
        let mut foes: Vec<String> = enemy.players.iter().map(|e| e.faction.clone()).collect();
        foes.sort();
        let start_min = ((now / 1000) as i64 - stats.tick / 19) / 60;
        let suffix = format!("_{}_vs_{}.jsonl", p.faction, foes.join("+"));
        let dir = sh.runtime_dir.join("gm");
        let _ = std::fs::create_dir_all(&dir);
        // Continue the same match after a re-inject: the newest file of this line-up that has no
        // outcome yet, whose last tick is not ahead of the battle's, written in the last hour.
        // (The start-minute estimate alone drifts when the game was paused.)
        let existing = std::fs::read_dir(&dir).ok().and_then(|rd| {
            let mut cands: Vec<std::path::PathBuf> = rd
                .filter_map(|e| e.ok())
                .map(|e| e.path())
                .filter(|path| path.file_name().is_some_and(|n| n.to_string_lossy().ends_with(&suffix)))
                .filter(|path| {
                    let text = std::fs::read_to_string(path).unwrap_or_default();
                    let last_tick = text
                        .lines()
                        .rev()
                        .find_map(|l| l.split("\"tick\":").nth(1).and_then(|r| r.split(',').next()).and_then(|v| v.parse::<i64>().ok()))
                        .unwrap_or(i64::MAX);
                    let fresh = std::fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|d| d.as_secs() < 3600);
                    // A re-inject resumes within seconds: the file's last tick must be at most
                    // 2 minutes of battle time behind (a stale split file is thousands behind).
                    let near = stats.tick - last_tick <= 19 * 120;
                    !text.contains("\"t\":\"outcome\"") && last_tick <= stats.tick && fresh && near
                })
                .collect();
            cands.sort();
            cands.pop()
        });
        let path = existing.clone().unwrap_or_else(|| dir.join(format!("{start_min}{suffix}")));
        if existing.is_none() {
            let mut players = String::new();
            for (i, e) in enemy.players.iter().enumerate() {
                let _ = write!(
                    players,
                    "{}{{\"slot\":{},\"faction\":\"{}\",\"team\":\"{}\",\"ai\":{},\"name\":\"{}\"}}",
                    if i > 0 { "," } else { "" },
                    e.slot,
                    esc(&e.faction),
                    esc(&e.team),
                    e.ai,
                    esc(&e.name)
                );
            }
            // Scenario: ScenarioModes flags (8 Skirmish, 4 Campaign, 1 Singleplayer…), MissionType
            // (8 Pathway…), identifier. Learning uses skirmish matches only.
            let (scen_id, scen_mode, mission) = crate::shared::get()
                .and_then(|sh| {
                    let (api, ix) = (sh.api.get()?, sh.index.get()?);
                    let c = crate::dossier::Ctx::new(sh, api, ix);
                    let sc = c.obj(crate::dossier::battle_root(sh, api).ok()?, "_scenarioConfig").ok()?;
                    Some((
                        c.string(sc, "<Identifier>k__BackingField").unwrap_or_default(),
                        c.int(sc, "<ScenarioType>k__BackingField").unwrap_or(-1),
                        c.int(sc, "MissionType").unwrap_or(-1),
                    ))
                })
                .unwrap_or_default();
            let networked = stats.kind.is_networked();
            let line = format!(
                "{{\"t\":\"match\",\"wall_ms\":{now},\"start_min\":{start_min},\"tick\":{},\"slot\":{},\"team\":{our_team},\"faction\":\"{}\",\"subfaction\":\"{}\",\"scenario\":\"{}\",\"scenario_modes\":{scen_mode},\"skirmish\":{},\"mission_type\":{mission},\"handler\":\"{}\",\"humans\":{},\"networked\":{networked},\"track\":\"{}\",\"enemies\":[{players}]}}",
                stats.tick,
                p.slot,
                esc(&p.faction),
                esc(&p.sub_faction),
                esc(&scen_id),
                scen_mode >= 0 && scen_mode & 8 != 0,
                esc(stats.kind.short_handler()),
                stats.kind.humans,
                esc(&crate::matchkind::track(networked, scen_mode, &scen_id))
            );
            if let Err(e) = append(&path, &line) {
                st.last_error = e;
                return;
            }
            st.lines += 1;
            log!("gm: recording to {}", path.display());
        } else {
            log!("gm: continuing {}", path.display());
        }
        st.file = Some(path);
    }
    let Some(path) = st.file.clone() else { return };

    // Outcome, as soon as the game reports it.
    if !st.outcome_written {
        if let Some(v) = stats.outcome.verdict(our_team) {
            let line = format!(
                "{{\"t\":\"outcome\",\"wall_ms\":{now},\"tick\":{},\"verdict\":\"{v}\",\"result\":{},\"finished_type\":{},\"winning\":{:?},\"losing\":{:?}}}",
                stats.tick, stats.outcome.result, stats.outcome.finished_type, stats.outcome.winning_teams, stats.outcome.losing_teams
            );
            // Record a final sample before the outcome.
            if stats.error.is_empty() {
                write_sample(sh, st, &p, &stats, now, &path);
            }
            match append(&path, &line) {
                Ok(()) => {
                    st.outcome_written = true;
                    st.lines += 1;
                    log!("gm: match outcome {v} recorded");
                    // Learn from it right away (out of process).
                    crate::gamemaster::refit_in_background(sh);
                }
                Err(e) => st.last_error = e,
            }
        }
    }

    // Periodic sample.
    if now.saturating_sub(st.last_sample_ms) < SAMPLE_MS || !stats.error.is_empty() {
        if !stats.error.is_empty() {
            st.last_error = stats.error.clone();
        }
        return;
    }
    write_sample(sh, st, &p, &stats, now, &path);
}

/// Append one sample line.
fn write_sample(sh: &Shared, st: &mut State, p: &crate::player::PlayerSnapshot, stats: &crate::stats::StatsSnapshot, now: u64, path: &std::path::Path) {
    st.last_sample_ms = now;
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else { return };
    let c = crate::dossier::Ctx::new(sh, api, ix);
    let bal = |n: &str| p.resources.iter().find(|r| r.name.eq_ignore_ascii_case(n)).map(|r| r.balance).unwrap_or(f32::NAN);
    let income = crate::autounits::req_income(&c, p.slot);
    let enemy = crate::enemy::build_snapshot(sh, p.slot);
    let mut hp = [0.0f32; 4];
    for u in enemy.players.iter().flat_map(|e| e.units.iter()) {
        if let Some((cur, _)) = u.health.filter(|h| h.0 > 0.0) {
            hp[crate::weapondata::rating_class(u.tag)] += cur;
        }
    }
    let mut ours: HashMap<String, u32> = HashMap::new();
    for u in crate::units::build_snapshot(sh, p.slot).rows {
        *ours.entry(u.identifier).or_default() += 1;
    }
    let mut ours_v: Vec<_> = ours.into_iter().collect();
    ours_v.sort();
    let ours_s: Vec<String> = ours_v.iter().map(|(k, n)| format!("\"{}\":{n}", esc(k))).collect();
    let mut army: Vec<_> = stats.army_rating.iter().collect();
    army.sort_by_key(|x| *x.0);
    let army_s: Vec<String> = army.iter().map(|(s, (_, r, _))| format!("\"{s}\":{}", num(*r))).collect();
    let ident_s: Vec<String> = stats.per_ident.iter().map(|(t, s, id, v)| format!("[{t},{s},\"{}\",{}]", esc(id), num(*v))).collect();
    let int_s: Vec<String> = stats.per_int.iter().map(|(t, s, k, v)| format!("[{t},{s},{k},{}]", num(*v))).collect();
    let kill_s: Vec<String> = stats.killed_by_type.iter().map(|(id, n)| format!("\"{}\":{n}", esc(id))).collect();
    let gctx = crate::gamemaster::context(sh);
    let line = format!(
        "{{\"t\":\"sample\",\"wall_ms\":{now},\"withheld\":false,\"profile\":\"{}\",\"learn\":{},\"gm\":{},\"posture\":\"{}\",\"tick\":{},\"req\":{},\"power\":{},\"waaagh\":{},\"pop_free\":{},\"income_req_gross\":{},\"income_req_net\":{},\"army\":{{{}}},\"enemy_hp\":[{},{},{},{}],\"ours\":{{{}}},\"ident\":[{}],\"slot_totals\":[{}],\"killed_by_type\":{{{}}}}}",
        gctx.as_ref().map(|c| c.profile.as_str()).unwrap_or(""),
        gctx.as_ref().is_some_and(|c| crate::gamemaster::learning_active(sh, c)),
        crate::gamemaster::controlling(),
        crate::gamemaster::LAST_POSTURE.lock().map(|g| g.clone()).unwrap_or_default(),
        stats.tick,
        num(bal("Requisition")),
        num(bal("Power")),
        num(bal("Waaagh")),
        num(bal("Population")),
        income.map(|x| num(x.0)).unwrap_or_else(|| "null".into()),
        income.map(|x| num(x.1)).unwrap_or_else(|| "null".into()),
        army_s.join(","),
        num(hp[0]),
        num(hp[1]),
        num(hp[2]),
        num(hp[3]),
        ours_s.join(","),
        ident_s.join(","),
        int_s.join(","),
        kill_s.join(",")
    );
    match append(&path, &line) {
        Ok(()) => {
            st.lines += 1;
            st.last_error.clear();
        }
        Err(e) => st.last_error = e,
    }
}

/// `gm history`: one line per recorded match (newest first).
pub fn history(sh: &Shared) -> String {
    let dir = sh.runtime_dir.join("gm");
    let mut files: Vec<_> = std::fs::read_dir(&dir).map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "jsonl")).collect()).unwrap_or_default();
    files.sort();
    files.reverse();
    let mut s = format!("{}\n", status_line());
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap_or_default();
        let samples = text.lines().filter(|l| l.contains("\"t\":\"sample\"")).count();
        let last_tick = text
            .lines()
            .rev()
            .find_map(|l| l.split("\"tick\":").nth(1).and_then(|r| r.split(',').next()).and_then(|v| v.parse::<i64>().ok()))
            .unwrap_or(0);
        let verdict = text.lines().find(|l| l.contains("\"t\":\"outcome\"")).and_then(|l| l.split("\"verdict\":\"").nth(1)).and_then(|r| r.split('"').next()).unwrap_or("no outcome");
        let _ = writeln!(s, "{}  {} samples, {:.1} min, {}", f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), samples, last_tick as f32 / 19.0 / 60.0, verdict);
    }
    s
}
