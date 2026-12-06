//! MAP page and live fight detection (worker thread, read-only).
//! Positions are the game's own: `Unit.<Position>` (UnitRow x, y) and
//! `StructureSharedState.Position` (BuildingRow x, y), in world units (about -700..700 seen).
//! A unit is "hit" when its DamageModel._latestDamageTakenTick is within HIT_TICKS of now; hit
//! units (both sides) within FIGHT_LINK of each other form one fight zone (single linkage).
//! Enemy squads within NEAR_BASE of our HQ / production buildings count as "at our base", which
//! GAMEMASTER uses as an early warning before buildings take damage.
//! Enemy data comes from the ENEMY snapshot.

use std::fmt::Write as _;

use crate::shared::Shared;

pub const HIT_TICKS: i64 = 95;
pub const FIGHT_LINK: f32 = 45.0;
pub const NEAR_BASE: f32 = 90.0;

#[derive(Clone, Debug, Default)]
pub struct Dot {
    pub x: f32,
    pub y: f32,
    pub label: String,
    pub hit: bool,
    /// 0..1 health, None = unknown
    pub health: Option<f32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fight {
    pub x: f32,
    pub y: f32,
    pub radius: f32,
    pub ours: usize,
    pub enemies: usize,
    /// Nearest of our base buildings, and its distance.
    pub near: String,
    pub near_dist: f32,
}

#[derive(Clone, Debug, Default)]
pub struct MapSnapshot {
    pub error: String,
    pub tick: i64,
    pub bounds: [f32; 4],
    pub our_units: Vec<Dot>,
    pub enemy_units: Vec<Dot>,
    pub our_buildings: Vec<Dot>,
    pub enemy_buildings: Vec<Dot>,
    pub fights: Vec<Fight>,
    /// Enemy squads within NEAR_BASE of our HQ / production buildings.
    pub enemies_at_base: usize,
    pub base_names_threatened: Vec<String>,
}

/// Group hit points (x, y, is_ours) into fight zones (pure; single linkage within `link`).
pub fn cluster(points: &[(f32, f32, bool)], link: f32) -> Vec<Fight> {
    let n = points.len();
    let mut comp: Vec<usize> = (0..n).collect();
    fn find(c: &mut Vec<usize>, i: usize) -> usize {
        let mut r = i;
        while c[r] != r {
            r = c[r];
        }
        let mut j = i;
        while c[j] != r {
            let nx = c[j];
            c[j] = r;
            j = nx;
        }
        r
    }
    for i in 0..n {
        for j in (i + 1)..n {
            let (dx, dy) = (points[i].0 - points[j].0, points[i].1 - points[j].1);
            if dx * dx + dy * dy <= link * link {
                let (a, b) = (find(&mut comp, i), find(&mut comp, j));
                comp[a] = b;
            }
        }
    }
    let mut groups: std::collections::BTreeMap<usize, Vec<usize>> = std::collections::BTreeMap::new();
    for i in 0..n {
        let r = find(&mut comp, i);
        groups.entry(r).or_default().push(i);
    }
    let mut out: Vec<Fight> = groups
        .values()
        .map(|g| {
            let cx = g.iter().map(|&i| points[i].0).sum::<f32>() / g.len() as f32;
            let cy = g.iter().map(|&i| points[i].1).sum::<f32>() / g.len() as f32;
            let radius = g.iter().map(|&i| ((points[i].0 - cx).powi(2) + (points[i].1 - cy).powi(2)).sqrt()).fold(0.0f32, f32::max) + 15.0;
            Fight { x: cx, y: cy, radius, ours: g.iter().filter(|&&i| points[i].2).count(), enemies: g.iter().filter(|&&i| !points[i].2).count(), ..Default::default() }
        })
        .collect();
    out.sort_by(|a, b| (b.ours + b.enemies).cmp(&(a.ours + a.enemies)));
    out
}

fn short(id: &str) -> String {
    let s = id.trim_start_matches("unit_").trim_start_matches("bdg_");
    let s = s.split_once('_').map(|(_, r)| r).unwrap_or(s);
    s.trim_end_matches("_default").to_string()
}

fn frac(h: Option<(f32, f32)>) -> Option<f32> {
    h.filter(|h| h.1 > 0.0).map(|h| (h.0 / h.1).clamp(0.0, 1.0))
}

pub fn build_snapshot(sh: &Shared) -> MapSnapshot {
    let mut m = MapSnapshot::default();
    let Some(p) = sh.player.lock().ok().and_then(|p| p.clone()).filter(|p| p.battle != 0) else {
        m.error = "no battle".into();
        return m;
    };
    let units = crate::units::build_snapshot(sh, p.slot);
    m.tick = units.tick;
    let tick = m.tick;
    let hit = |t: i64| t >= 0 && tick >= t && tick - t <= HIT_TICKS;
    let enemy = crate::enemy::build_snapshot(sh, p.slot);
    if !enemy.error.is_empty() {
        m.error = format!("enemy: {}", enemy.error);
    }
    // Same rule as enemy units: a dying squad (0 health, still active for a moment) is not drawn
    // and does not make a fight zone.
    for u in units.rows.iter().filter(|u| u.members > 0 && !u.in_reserve && u.health.is_some_and(|h| h.0 > 0.0)) {
        m.our_units.push(Dot { x: u.x, y: u.y, label: short(&u.identifier), hit: hit(u.latest_damage_tick), health: frac(u.health) });
    }
    for u in enemy.players.iter().flat_map(|e| e.units.iter()).filter(|u| u.members > 0 && !u.in_reserve && u.health.is_some_and(|h| h.0 > 0.0)) {
        m.enemy_units.push(Dot { x: u.x, y: u.y, label: short(&u.identifier), hit: hit(u.latest_damage_tick), health: frac(u.health) });
    }
    let (Some(api), Some(ix)) = (sh.api.get(), sh.index.get()) else { return m };
    let c = crate::dossier::Ctx::new(sh, api, ix);
    let bhit = |dm: usize| dm != 0 && hit(c.int(dm, "_latestDamageTakenTick").unwrap_or(-1));
    let ours_b = crate::buildings::build_snapshot(sh, p.slot).rows;
    for b in &ours_b {
        // Invulnerable flag poles / power nodes carry a 0/1 placeholder health: no value.
        m.our_buildings.push(Dot { x: b.x, y: b.y, label: short(&b.identifier), hit: !b.invulnerable && bhit(b.damage_model), health: if b.invulnerable { None } else { frac(b.health) } });
    }
    for b in enemy.players.iter().flat_map(|e| e.buildings.iter()) {
        m.enemy_buildings.push(Dot { x: b.x, y: b.y, label: short(&b.identifier), hit: !b.invulnerable && bhit(b.damage_model), health: if b.invulnerable { None } else { frac(b.health) } });
    }
    // Bounds of everything seen (with a margin), so the map keeps a stable frame.
    let all = m.our_units.iter().chain(&m.enemy_units).chain(&m.our_buildings).chain(&m.enemy_buildings);
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for d in all {
        b = [b[0].min(d.x), b[1].min(d.y), b[2].max(d.x), b[3].max(d.y)];
    }
    if b[0] <= b[2] {
        let pad = ((b[2] - b[0]).max(b[3] - b[1]) * 0.05).max(20.0);
        m.bounds = [b[0] - pad, b[1] - pad, b[2] + pad, b[3] + pad];
    }
    // Fights.
    let pts: Vec<(f32, f32, bool)> =
        m.our_units.iter().filter(|d| d.hit).map(|d| (d.x, d.y, true)).chain(m.enemy_units.iter().filter(|d| d.hit).map(|d| (d.x, d.y, false))).collect();
    m.fights = cluster(&pts, FIGHT_LINK);
    // Our base: HQ and production buildings.
    let base: Vec<&Dot> = m.our_buildings.iter().filter(|d| d.label.starts_with("hq") || d.label.starts_with("production")).collect();
    for f in m.fights.iter_mut() {
        if let Some((name, dist)) = base.iter().map(|d| (d.label.clone(), ((d.x - f.x).powi(2) + (d.y - f.y).powi(2)).sqrt())).min_by(|a, b| a.1.total_cmp(&b.1)) {
            f.near = name;
            f.near_dist = dist;
        }
    }
    for e in &m.enemy_units {
        if let Some(d) = base.iter().find(|d| ((d.x - e.x).powi(2) + (d.y - e.y).powi(2)).sqrt() <= NEAR_BASE) {
            m.enemies_at_base += 1;
            if !m.base_names_threatened.contains(&d.label) {
                m.base_names_threatened.push(d.label.clone());
            }
        }
    }
    m
}

impl Fight {
    /// ", 120 from our hq_s1", or nothing when we have no base buildings.
    pub fn where_text(&self) -> String {
        if self.near.is_empty() { String::new() } else { format!(", {:.0} from our {}", self.near_dist, self.near.trim_end_matches("_s1")) }
    }
}

impl MapSnapshot {
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        if !self.error.is_empty() {
            let _ = writeln!(s, "error: {}", self.error);
        }
        let _ = writeln!(
            s,
            "tick {} | bounds x {:.0}..{:.0} y {:.0}..{:.0} | ours {} units {} buildings | enemy {} units {} buildings | {} fight(s) | enemy squads at our base: {}{}",
            self.tick,
            self.bounds[0],
            self.bounds[2],
            self.bounds[1],
            self.bounds[3],
            self.our_units.len(),
            self.our_buildings.len(),
            self.enemy_units.len(),
            self.enemy_buildings.len(),
            self.fights.len(),
            self.enemies_at_base,
            if self.base_names_threatened.is_empty() { String::new() } else { format!(" (near {})", self.base_names_threatened.join(", ")) }
        );
        for f in &self.fights {
            let _ = writeln!(s, "  fight at ({:.0}, {:.0}) r {:.0}: {} ours vs {} enemy{}", f.x, f.y, f.radius, f.ours, f.enemies, f.where_text());
        }
        for (title, v) in [("our units", &self.our_units), ("enemy units", &self.enemy_units), ("our buildings", &self.our_buildings)] {
            let _ = writeln!(s, "{title}:");
            for d in v.iter() {
                let _ = writeln!(s, "  ({:>6.0}, {:>6.0}) {:<32} {}{}", d.x, d.y, d.label, d.health.map(|h| format!("{:.0}%", h * 100.0)).unwrap_or_default(), if d.hit { " HIT" } else { "" });
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clusters_fights_by_distance() {
        let pts = [(0.0, 0.0, true), (30.0, 0.0, false), (60.0, 0.0, false), (500.0, 500.0, true), (510.0, 505.0, false)];
        let f = cluster(&pts, FIGHT_LINK);
        assert_eq!(f.len(), 2);
        assert_eq!((f[0].ours, f[0].enemies), (1, 2), "chain within 45 links into one fight");
        assert_eq!((f[1].ours, f[1].enemies), (1, 1));
        assert!((f[0].x - 30.0).abs() < 1e-3);
    }

    #[test]
    fn no_hits_no_fights() {
        assert!(cluster(&[], FIGHT_LINK).is_empty());
    }
}
