//! SVG rendering of a `MapData`, and of a match state over it (1 px = 10 units, y
//! flipped so Blue is bottom-left).

use moba_core::map::grid::inside_polygon;
use moba_core::map::{BushId, CampKind, MAP_SIZE, MapData, StructureKind};
use moba_core::orders::WardKind;
use moba_core::unit::{MinionKind, MonsterKind, Unit, UnitKind};
use moba_core::{Game, Team, Vec2, vision};
use std::collections::VecDeque;
use std::fmt::Write;

const SCALE: f32 = 10.0;
const SIZE: f32 = MAP_SIZE / SCALE;

const GROUND: &str = "#7a8a5c";
const RIVER: &str = "#4f86a8";
const WALL: &str = "#23261f";
const WALL_EDGE: &str = "#3a3f33";
/// Width of the outline around each wall, in pixels.
const WALL_EDGE_WIDTH: f32 = 3.0;
const BUSH: &str = "#3f8a35";
const BUSH_EDGE: &str = "#2b6224";
/// Width of the outline around each bush, in pixels.
const BUSH_EDGE_WIDTH: f32 = 1.5;
const LANE: &str = "#cdbb8a";
const CAMP: &str = "#e8c25a";
const LABEL: &str = "#f7f3e6";
const HALO: &str = "#1b1d18";

/// Half-width of the tinted river band, perpendicular to the anti-diagonal.
const RIVER_HALF_WIDTH: f32 = 780.0;
/// Radius of the tinted water around each epic pit.
const PIT_WATER_RADIUS: f32 = 1350.0;
/// Distance from the map edge where the river band ends, at the corner walls.
const RIVER_END: f32 = 600.0;
/// Approximate width of one label character at font size 12, in pixels.
const LABEL_CHAR_W: f32 = 6.5;
/// Ember, Titan.
const PIT_COLORS: [&str; 2] = ["#f08a3c", "#a46ad8"];
/// Radius of the drawn pit floor.
const PIT_FLOOR_RADIUS: f32 = 600.0;

// Match state drawings (`render_state_svg`), sizes in pixels.
const CHAMPION_R: f32 = 8.0;
const CHAMPION_BAR_W: f32 = 22.0;
const MINION_R: f32 = 3.0;
const LARGE_MINION_R: f32 = 4.0;
/// Several minions on one spot.
const MINION_STACK_R: f32 = 5.0;
const WARD_R: f32 = 5.0;
const HP_HEIGHT: f32 = 4.0;
/// Space between an HP bar and the top of its unit.
const HP_GAP: f32 = 2.0;
const HP: &str = "#5fd35f";
const STEALTH_WARD: &str = "#f3e26a";
const SENTRY_WARD: &str = "#ff7be5";
/// Opacity of the units Blue cannot see.
const HIDDEN_OPACITY: f32 = 0.5;
const RUBBLE: &str = "#5b5e55";
const RUBBLE_EDGE: &str = "#2c2e29";
const FOG: &str = "#0d1220";
/// Side of a fog sample, in map units: one pixel.
const FOG_CELL: f32 = SCALE;
/// Standard deviation of the blur on the fog's edges, in pixels.
const FOG_BLUR: f32 = 1.5;

fn px(p: Vec2) -> (f32, f32) {
    (p.x / SCALE, (MAP_SIZE - p.y) / SCALE)
}

fn team_color(team: Team) -> &'static str {
    match team {
        Team::Blue => "#3b7be0",
        Team::Red => "#de4a4a",
    }
}

fn points(poly: &[Vec2]) -> String {
    let mut s = String::new();
    for (i, p) in poly.iter().enumerate() {
        let (x, y) = px(*p);
        if i > 0 {
            s.push(' ');
        }
        let _ = write!(s, "{x:.1},{y:.1}");
    }
    s
}

pub fn render_map_svg(map: &MapData) -> String {
    let mut s = String::new();
    open(&mut s);
    terrain(&mut s, map);
    pit_markers(&mut s, map);
    camps(&mut s, map, true);
    for st in &map.structures {
        structure(&mut s, st.kind, st.pos, team_color(st.team), LABEL);
    }
    labels(&mut s, map);
    s.push_str("</svg>\n");
    s
}

/// A match state over the map. Blue's fog of war shades the terrain where Blue has no
/// vision; over it come the structures (destroyed ones grey; both teams always see
/// them), then every living unit (wards, minions, monsters, and champions lettered
/// by champion), faded when Blue cannot see it. Structures, champions, and buff and
/// epic monsters have HP bars. A title names the dead champions.
pub fn render_state_svg(game: &Game) -> String {
    let map = &game.map;
    let mut s = String::new();
    open(&mut s);
    terrain(&mut s, map);
    camps(&mut s, map, false);
    fog(&mut s, game, Team::Blue);
    // The boxes every marker drawn so far takes up (HP bars included), which the
    // champion markers keep clear of.
    let mut taken: Vec<[f32; 4]> = Vec::new();
    for u in &game.units {
        let (UnitKind::Structure(st), Some(team)) = (&u.kind, u.team) else {
            continue;
        };
        let (x, y) = px(u.pos);
        let (half_w, half_h) = structure_half_size(st.kind);
        if u.alive {
            structure(&mut s, st.kind, u.pos, team_color(team), LABEL);
            hp_bar(&mut s, x, y - half_h - 1.0, 2.0 * half_w + 6.0, hp_frac(u));
        } else {
            structure(&mut s, st.kind, u.pos, RUBBLE, RUBBLE_EDGE);
        }
        let bar_top = y - half_h - 1.0 - HP_GAP - HP_HEIGHT;
        taken.push([
            x - half_w - 3.0,
            bar_top,
            x + half_w + 3.0,
            y + half_h + 1.0,
        ]);
    }
    let living = || game.units.iter().filter(|u| u.alive);
    let seen = |u: &Unit| u.visible_to[Team::Blue.index()];
    for u in living() {
        if let UnitKind::Ward(w) = &u.kind {
            faded(&mut s, seen(u), |s| taken.push(ward(s, u, w.kind)));
        }
    }
    // A wave's minions walk the same path at the same speed, so several often stand
    // on one spot: minions of a kind within a stack disc's radius of the first one
    // (and seen by Blue alike) are drawn once, as a disc showing how many there are.
    let mut stacks: Vec<(Vec2, &str, f32, bool, u32)> = Vec::new();
    for u in living() {
        let UnitKind::Minion(m) = &u.kind else {
            continue;
        };
        let r = match m.kind {
            MinionKind::Melee | MinionKind::Caster => MINION_R,
            MinionKind::Siege | MinionKind::Super => LARGE_MINION_R,
        };
        let (color, visible) = (u.team.map_or(CAMP, team_color), seen(u));
        let near = (stacks.iter_mut()).find(|(pos, c, size, v, _)| {
            *c == color
                && *size == r
                && *v == visible
                && pos.distance(u.pos) < MINION_STACK_R * SCALE
        });
        match near {
            Some((.., count)) => *count += 1,
            None => stacks.push((u.pos, color, r, visible, 1)),
        }
    }
    for (pos, color, r, visible, count) in stacks {
        let (x, y) = px(pos);
        let r = if count > 1 { MINION_STACK_R } else { r };
        faded(&mut s, visible, |s| {
            let _ = writeln!(
                s,
                r#"<circle class="minion" cx="{x:.1}" cy="{y:.1}" r="{r}" fill="{color}" stroke="{HALO}" stroke-width="0.8"/>"#
            );
            if count > 1 {
                let _ = writeln!(
                    s,
                    r#"<text x="{x:.1}" y="{:.1}" font-size="7" font-weight="bold" text-anchor="middle" fill="{LABEL}">{count}</text>"#,
                    y + 2.5
                );
            }
        });
        let r = r + 0.4;
        taken.push([x - r, y - r, x + r, y + r]);
    }
    for u in living() {
        if let Some(m) = u.monster() {
            faded(&mut s, seen(u), |s| taken.push(monster(s, u, m.kind)));
        }
    }
    let champions: Vec<&Unit> = living().filter(|u| u.champion().is_some()).collect();
    for (u, (x, y)) in champions.iter().zip(champion_spots(map, &champions, taken)) {
        let Some(c) = u.champion() else { continue };
        let color = u.team.map_or(CAMP, team_color);
        let letter = &format!("{:?}", c.champ)[..1];
        faded(&mut s, seen(u), |s| {
            let _ = writeln!(
                s,
                r#"<g class="champion"><circle cx="{x:.1}" cy="{y:.1}" r="{CHAMPION_R}" fill="{color}" stroke="{LABEL}" stroke-width="1.5"/><text x="{x:.1}" y="{:.1}" font-size="10" font-weight="bold" text-anchor="middle" fill="{LABEL}">{letter}</text></g>"#,
                y + 3.5
            );
            hp_bar(s, x, y - CHAMPION_R - 0.75, CHAMPION_BAR_W, hp_frac(u));
        });
    }
    let t = game.game_secs() as u32;
    let mut title = format!(
        "seed {} at {}:{:02}, shaded where Blue has no vision",
        game.config.seed,
        t / 60,
        t % 60
    );
    let dead: Vec<String> = (game.units.iter())
        .filter(|u| !u.alive)
        .filter_map(|u| Some(format!("{:?} {:?}", u.team?, u.champion()?.champ)))
        .collect();
    if !dead.is_empty() {
        let _ = write!(title, "; dead: {}", dead.join(", "));
    }
    let _ = writeln!(
        s,
        r#"<text x="10" y="20" font-size="13" fill="{LABEL}" stroke="{HALO}" stroke-width="3" paint-order="stroke">{title}</text>"#
    );
    s.push_str("</svg>\n");
    s
}

/// Draws with `draw`, in a faded group unless `seen`.
fn faded(s: &mut String, seen: bool, draw: impl FnOnce(&mut String)) {
    if !seen {
        let _ = writeln!(s, r#"<g opacity="{HIDDEN_OPACITY}">"#);
    }
    draw(s);
    if !seen {
        s.push_str("</g>\n");
    }
}

fn open(s: &mut String) {
    let _ = writeln!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{SIZE}" height="{SIZE}" viewBox="0 0 {SIZE} {SIZE}" font-family="Helvetica, Arial, sans-serif">"#
    );
}

/// Ground, river, pits, lanes, walls, bushes, and fountains.
fn terrain(s: &mut String, map: &MapData) {
    let _ = writeln!(
        s,
        r#"<rect width="{SIZE}" height="{SIZE}" fill="{GROUND}"/>"#
    );

    // River: a band along the anti-diagonal, ending at the corner walls past the
    // side-lane bends, widening into a pool around each pit.
    let (x0, y0) = px(Vec2::new(RIVER_END, MAP_SIZE - RIVER_END));
    let (x1, y1) = px(Vec2::new(MAP_SIZE - RIVER_END, RIVER_END));
    let _ = writeln!(
        s,
        r#"<line x1="{x0:.1}" y1="{y0:.1}" x2="{x1:.1}" y2="{y1:.1}" stroke="{RIVER}" stroke-width="{:.1}"/>"#,
        2.0 * RIVER_HALF_WIDTH / SCALE
    );
    for (pit, color) in map.pits.iter().zip(PIT_COLORS) {
        let (x, y) = px(*pit);
        let _ = writeln!(
            s,
            r#"<circle cx="{x:.1}" cy="{y:.1}" r="{:.1}" fill="{RIVER}"/>"#,
            PIT_WATER_RADIUS / SCALE
        );
        let _ = writeln!(
            s,
            r#"<circle cx="{x:.1}" cy="{y:.1}" r="{:.1}" fill="{color}" fill-opacity="0.4"/>"#,
            PIT_FLOOR_RADIUS / SCALE
        );
    }

    // Lanes: a faint road with a thin centre line.
    for lane in &map.lanes[Team::Blue.index()] {
        let pts = points(lane);
        let _ = writeln!(
            s,
            r#"<polyline points="{pts}" fill="none" stroke="{LANE}" stroke-opacity="0.35" stroke-width="70" stroke-linejoin="round" stroke-linecap="round"/>"#
        );
        let _ = writeln!(
            s,
            r#"<polyline points="{pts}" fill="none" stroke="{LANE}" stroke-width="2" stroke-dasharray="8 6"/>"#
        );
    }

    // Outlines first, then fills, so overlapping wall pieces show no inner seams.
    for wall in &map.walls {
        let _ = writeln!(
            s,
            r#"<polygon points="{}" fill="{WALL_EDGE}" stroke="{WALL_EDGE}" stroke-width="{WALL_EDGE_WIDTH}" stroke-linejoin="round"/>"#,
            points(wall)
        );
    }
    for wall in &map.walls {
        let _ = writeln!(s, r#"<polygon points="{}" fill="{WALL}"/>"#, points(wall));
    }
    for bush in &map.bushes {
        let _ = writeln!(
            s,
            r#"<polygon points="{}" fill="{BUSH}" stroke="{BUSH_EDGE}" stroke-width="{BUSH_EDGE_WIDTH}" stroke-linejoin="round"/>"#,
            points(&bush.polygon)
        );
    }

    for team in Team::ALL {
        let (x, y) = px(map.fountains[team.index()]);
        let c = team_color(team);
        let _ = writeln!(
            s,
            r#"<circle cx="{x:.1}" cy="{y:.1}" r="{:.1}" fill="{c}" fill-opacity="0.3" stroke="{c}" stroke-width="2"/>"#,
            map.fountain_radius / SCALE
        );
    }
}

/// A disc on each pit where its epic monster spawns. Only the map image has them:
/// in a match state a disc there would read as the monster, alive or not.
fn pit_markers(s: &mut String, map: &MapData) {
    for (pit, color) in map.pits.iter().zip(PIT_COLORS) {
        let (x, y) = px(*pit);
        let _ = writeln!(
            s,
            r#"<circle cx="{x:.1}" cy="{y:.1}" r="9" fill="{color}" stroke="{HALO}" stroke-width="1.5"/>"#
        );
    }
}

/// Each camp's ring, with a dot where each of its monsters spawns when `spawns` is set.
fn camps(s: &mut String, map: &MapData, spawns: bool) {
    for camp in &map.camps {
        let (x, y) = px(camp.pos);
        let buff = matches!(camp.kind, CampKind::Haste | CampKind::Fury);
        let _ = writeln!(
            s,
            r#"<circle cx="{x:.1}" cy="{y:.1}" r="{}" fill="{CAMP}" fill-opacity="0.25" stroke="{CAMP}" stroke-width="1.5"/>"#,
            if buff { 26 } else { 22 }
        );
        if !spawns {
            continue;
        }
        for off in &camp.monster_offsets {
            let (mx, my) = px(camp.pos + *off);
            let _ = writeln!(
                s,
                r#"<circle cx="{mx:.1}" cy="{my:.1}" r="{}" fill="{CAMP}" stroke="{HALO}" stroke-width="1"/>"#,
                if buff { 7.0 } else { 4.5 }
            );
        }
    }
}

/// Half the drawn width and height of a structure's shape, in pixels.
fn structure_half_size(kind: StructureKind) -> (f32, f32) {
    match kind {
        StructureKind::Tower { .. } => (8.0, 8.0),
        StructureKind::CoreTower { .. } => (12.0, 12.0),
        StructureKind::Barracks { .. } => (13.0, 7.0),
        StructureKind::Core => (22.0, 22.0),
    }
}

fn structure(s: &mut String, kind: StructureKind, pos: Vec2, fill: &str, stroke: &str) {
    let (x, y) = px(pos);
    let attrs = format!(r#"class="structure" fill="{fill}" stroke="{stroke}" stroke-width="2""#);
    let _ = match kind {
        StructureKind::Tower { .. } => writeln!(
            s,
            r#"<rect {attrs} x="{:.1}" y="{:.1}" width="16" height="16"/>"#,
            x - 8.0,
            y - 8.0
        ),
        StructureKind::CoreTower { .. } => writeln!(
            s,
            r#"<polygon {attrs} points="{x:.1},{:.1} {:.1},{y:.1} {x:.1},{:.1} {:.1},{y:.1}"/>"#,
            y - 12.0,
            x + 12.0,
            y + 12.0,
            x - 12.0
        ),
        StructureKind::Barracks { .. } => writeln!(
            s,
            r#"<rect {attrs} x="{:.1}" y="{:.1}" width="26" height="14" rx="3"/>"#,
            x - 13.0,
            y - 7.0
        ),
        StructureKind::Core => {
            writeln!(s, r#"<circle {attrs} cx="{x:.1}" cy="{y:.1}" r="22"/>"#)
        }
    };
}

/// Labels for named places; structures are identified by their shapes, and a
/// landmark sharing a spot with an earlier one is not labelled twice. Camp and pit
/// labels sit clear of their markers. Each label takes the first candidate position
/// that does not overlap an earlier label.
fn labels(s: &mut String, map: &MapData) {
    let camp_spots: Vec<Vec2> = map.camps.iter().map(|c| c.pos).collect();
    let mut taken: Vec<Vec2> = map.structures.iter().map(|st| st.pos).collect();
    let mut boxes: Vec<[f32; 4]> = Vec::new();
    for l in &map.landmarks {
        if taken.contains(&l.pos) {
            continue;
        }
        taken.push(l.pos);
        let (x, y) = px(l.pos);
        let half_w = l.name.len() as f32 * LABEL_CHAR_W / 2.0;
        let dys: &[f32] = if camp_spots.contains(&l.pos) {
            &[38.0, -30.0]
        } else if map.pits.contains(&l.pos) {
            &[24.0, -16.0]
        } else {
            &[4.0, -12.0, 20.0, -28.0, 36.0]
        };
        let label_box = |dy: f32| [x - half_w, y + dy - 10.0, x + half_w, y + dy + 3.0];
        let overlaps = |b: [f32; 4]| {
            boxes
                .iter()
                .any(|o| b[0] < o[2] && o[0] < b[2] && b[1] < o[3] && o[1] < b[3])
        };
        let dy = dys
            .iter()
            .copied()
            .find(|&dy| !overlaps(label_box(dy)))
            .unwrap_or(dys[0]);
        boxes.push(label_box(dy));
        let _ = writeln!(
            s,
            r#"<text x="{x:.1}" y="{:.1}" font-size="12" text-anchor="middle" fill="{LABEL}" stroke="{HALO}" stroke-width="3" paint-order="stroke">{}</text>"#,
            y + dy,
            l.name
        );
    }
}

/// Where each of `champions` is drawn, in pixels: the spot nearest its position
/// (searching outward in 2 px steps, up to 60 px) where its marker and HP bar overlap
/// none of the `taken` boxes (every other marker, HP bars included) and no champion
/// drawn before it, and its marker, outline included, overlaps no wall as drawn.
/// Units walk through structures and through each other, and stand closer to walls
/// than a marker's radius, so a marker may move a little off its unit.
fn champion_spots(map: &MapData, champions: &[&Unit], mut taken: Vec<[f32; 4]>) -> Vec<(f32, f32)> {
    let champion_box = |(x, y): (f32, f32)| {
        let (half_w, r) = (CHAMPION_BAR_W / 2.0, CHAMPION_R + 0.75);
        [x - half_w, y - r - HP_GAP - HP_HEIGHT, x + half_w, y + r]
    };
    // Boxes closer than a pixel count as overlapping.
    let clear = |b: [f32; 4], taken: &[[f32; 4]]| {
        (taken.iter()).all(|t| {
            b[2] + 1.0 <= t[0] || t[2] + 1.0 <= b[0] || b[3] + 1.0 <= t[1] || t[3] + 1.0 <= b[1]
        })
    };
    // How near a marker's centre may come to a wall's polygon, in map units: the
    // marker's radius and outline, and the wall's outline.
    let reach = (CHAMPION_R + 0.75 + WALL_EDGE_WIDTH / 2.0) * SCALE;
    let walls: Vec<([f32; 4], &[Vec2])> = (map.walls.iter())
        .map(|w| {
            let b = bounds(w);
            let near = [b[0] - reach, b[1] - reach, b[2] + reach, b[3] + reach];
            (near, &w[..])
        })
        .collect();
    let off_walls = |(x, y): (f32, f32)| {
        let c = Vec2::new(x * SCALE, MAP_SIZE - y * SCALE);
        (walls.iter())
            .filter(|(b, _)| b[0] <= c.x && c.x <= b[2] && b[1] <= c.y && c.y <= b[3])
            .all(|&(_, w)| {
                let mut edges = (0..w.len()).map(|i| (w[i], w[(i + 1) % w.len()]));
                !inside_polygon(c, w) && edges.all(|(a, b)| c.distance_to_segment(a, b) >= reach)
            })
    };
    let mut offsets: Vec<(f32, f32)> = (-30..=30)
        .flat_map(|dy| (-30..=30).map(move |dx| (2.0 * dx as f32, 2.0 * dy as f32)))
        .collect();
    offsets.sort_by(|a, b| (a.0 * a.0 + a.1 * a.1).total_cmp(&(b.0 * b.0 + b.1 * b.1)));
    champions
        .iter()
        .map(|u| {
            let (x, y) = px(u.pos);
            let spot = (offsets.iter())
                .map(|&(dx, dy)| (x + dx, y + dy))
                .find(|&p| clear(champion_box(p), &taken) && off_walls(p))
                .unwrap_or((x, y));
            taken.push(champion_box(spot));
            spot
        })
        .collect()
}

/// The smallest box around `poly`, in map units: left, bottom, right, top.
fn bounds(poly: &[Vec2]) -> [f32; 4] {
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for p in poly {
        b = [b[0].min(p.x), b[1].min(p.y), b[2].max(p.x), b[3].max(p.y)];
    }
    b
}

fn hp_frac(u: &Unit) -> f32 {
    if u.stats.max_hp > 0.0 {
        (u.hp / u.stats.max_hp).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// An HP bar `width` pixels wide, centred on `x`, just above `top` (the top edge of
/// its unit's shape).
fn hp_bar(s: &mut String, x: f32, top: f32, width: f32, frac: f32) {
    let (left, y) = (x - width / 2.0, top - HP_GAP - HP_HEIGHT);
    let _ = writeln!(
        s,
        r#"<g class="hp"><rect x="{left:.1}" y="{y:.1}" width="{width:.1}" height="{HP_HEIGHT}" fill="{HALO}"/><rect x="{:.1}" y="{:.1}" width="{:.1}" height="{:.1}" fill="{HP}"/></g>"#,
        left + 0.5,
        y + 0.5,
        (width - 1.0) * frac,
        HP_HEIGHT - 1.0
    );
}

/// A ward: a diamond in its team's colour, outlined by kind. Returns the box it
/// takes up.
fn ward(s: &mut String, u: &Unit, kind: WardKind) -> [f32; 4] {
    let (x, y) = px(u.pos);
    let c = u.team.map_or(CAMP, team_color);
    let edge = match kind {
        WardKind::Stealth => STEALTH_WARD,
        WardKind::Sentry => SENTRY_WARD,
    };
    let r = WARD_R;
    let _ = writeln!(
        s,
        r#"<polygon class="ward" points="{x:.1},{:.1} {:.1},{y:.1} {x:.1},{:.1} {:.1},{y:.1}" fill="{c}" stroke="{edge}" stroke-width="1.5"/>"#,
        y - r,
        x + r,
        y + r,
        x - r
    );
    // The outline's corners reach about a pixel past the diamond.
    let r = r + 1.1;
    [x - r, y - r, x + r, y + r]
}

/// A jungle monster or epic objective; buff and epic monsters get HP bars. Returns
/// the box it takes up.
fn monster(s: &mut String, u: &Unit, kind: MonsterKind) -> [f32; 4] {
    let (x, y) = px(u.pos);
    let (r, color, bar) = match kind {
        MonsterKind::HasteGuardian | MonsterKind::FuryGuardian => (6.0, CAMP, true),
        MonsterKind::Ember => (11.0, PIT_COLORS[0], true),
        MonsterKind::Titan => (11.0, PIT_COLORS[1], true),
        _ => (3.5, CAMP, false),
    };
    let _ = writeln!(
        s,
        r#"<circle cx="{x:.1}" cy="{y:.1}" r="{r}" fill="{color}" stroke="{HALO}" stroke-width="1"/>"#
    );
    let edge = r + 0.5;
    if !bar {
        return [x - edge, y - edge, x + edge, y + edge];
    }
    let width = 2.0 * r + 8.0;
    hp_bar(s, x, y - edge, width, hp_frac(u));
    let top = y - edge - HP_GAP - HP_HEIGHT;
    [x - width / 2.0, top, x + width / 2.0, y + edge]
}

/// What a point holds, as the map's polygons draw it or as the navigation grid's
/// cell around it has it.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Ground {
    Open,
    Bush(BushId),
    Wall,
}

/// Shades the map where `team` has no vision (see `fog_samples`), as one path of row
/// runs so that no seams show between samples, blurred a little to smooth the pixel
/// steps. Walls, which nothing sees into, are left unshaded, except where a bush is
/// drawn over one. Runs at the map's edges reach past it, so the blur does not fade
/// the fog there.
fn fog(s: &mut String, game: &Game, team: Team) {
    let n = (MAP_SIZE / FOG_CELL) as usize;
    let fogged = fog_samples(game, team);
    let cell = FOG_CELL / SCALE;
    let margin = 4.0 * FOG_BLUR;
    let mut d = String::new();
    for row in 0..n {
        let fogged = &fogged[row * n..(row + 1) * n];
        let top = if row == n - 1 {
            -margin
        } else {
            SIZE - (row + 1) as f32 * cell
        };
        let bottom = if row == 0 {
            SIZE + margin
        } else {
            SIZE - row as f32 * cell
        };
        let mut col = 0;
        while col < n {
            if !fogged[col] {
                col += 1;
                continue;
            }
            let start = col;
            while col < n && fogged[col] {
                col += 1;
            }
            let left = if start == 0 {
                -margin
            } else {
                start as f32 * cell
            };
            let right = if col == n {
                SIZE + margin
            } else {
                col as f32 * cell
            };
            let _ = write!(d, "M{left:.1} {top:.1}H{right:.1}V{bottom:.1}H{left:.1}Z");
        }
    }
    let (m, w) = (-margin, SIZE + 2.0 * margin);
    let region = format!(r#"x="{m:.1}" y="{m:.1}" width="{w:.1}" height="{w:.1}""#);
    let _ = writeln!(
        s,
        r#"<defs><filter id="fog-blur" filterUnits="userSpaceOnUse" {region}><feGaussianBlur stdDeviation="{FOG_BLUR}"/></filter>"#
    );
    let _ = writeln!(
        s,
        r#"<mask id="fog-mask" maskUnits="userSpaceOnUse" {region}><rect {region} fill="white"/>"#
    );
    for wall in &game.map.walls {
        let _ = writeln!(s, r#"<polygon points="{}" fill="black"/>"#, points(wall));
    }
    // Bushes are drawn over walls (see `terrain`), so they are shaded even there.
    for bush in &game.map.bushes {
        let _ = writeln!(
            s,
            r#"<polygon points="{}" fill="white" stroke="white" stroke-width="{BUSH_EDGE_WIDTH}" stroke-linejoin="round"/>"#,
            points(&bush.polygon)
        );
    }
    s.push_str("</mask></defs>\n");
    let _ = writeln!(
        s,
        r#"<path class="fog" d="{d}" fill="{FOG}" fill-opacity="0.55" filter="url(#fog-blur)" mask="url(#fog-mask)"/>"#
    );
}

/// Whether the fog covers each pixel's centre (row by row, from the bottom), by
/// `vision::sees_point`. Vision follows the navigation grid, whose cells only
/// approximate the drawn walls and bushes, so the answers are settled by
/// `settle_fog` to follow the drawn outlines instead.
fn fog_samples(game: &Game, team: Team) -> Vec<bool> {
    let map = &game.map;
    let n = (MAP_SIZE / FOG_CELL) as usize;
    let at = |i: usize| Vec2::new((i % n) as f32 + 0.5, (i / n) as f32 + 0.5) * FOG_CELL;
    // What is drawn at each sample, walls first and bushes over them as in `terrain`.
    let mut drawn = vec![Ground::Open; n * n];
    let polygons = (map.walls.iter().map(|w| (&w[..], Ground::Wall)))
        .chain((map.bushes.iter()).map(|b| (&b.polygon[..], Ground::Bush(b.id))));
    for (poly, ground) in polygons {
        let [x0, y0, x1, y1] = bounds(poly);
        // The samples whose centres lie between `lo` and `hi` along one axis.
        let span = |lo: f32, hi: f32| {
            let first = (lo / FOG_CELL - 0.5).ceil().max(0.0) as usize;
            let last = (hi / FOG_CELL - 0.5).floor().min((n - 1) as f32);
            first..=last.max(0.0) as usize
        };
        for row in span(y0, y1) {
            for i in span(x0, x1).map(|col| row * n + col) {
                if inside_polygon(at(i), poly) {
                    drawn[i] = ground;
                }
            }
        }
    }
    let grid = &map.grid;
    let held = |p: Vec2| match grid.bush_at(p) {
        _ if !grid.is_walkable(p) => Ground::Wall,
        Some(b) => Ground::Bush(b),
        None => Ground::Open,
    };
    settle_fog(&drawn, n, |i| {
        let p = at(i);
        (held(p) == drawn[i]).then(|| !vision::sees_point(game, team, p))
    })
}

/// Whether the fog covers each sample of an `n` by `n` grid (row by row, from the
/// bottom), given what is `drawn` at each. `verdict` gives the vision rules' answer
/// for a sample not drawn as a wall, or `None` where its grid cell holds something
/// else than is drawn there. Every other sample takes the answer of the nearest
/// answered sample (in steps between neighbouring samples) drawn the same, and a wall
/// sample that of the nearest answered or settled sample of any kind, so the fog's
/// edges follow the drawn outlines, and run through walls only far from their edges.
fn settle_fog(drawn: &[Ground], n: usize, verdict: impl Fn(usize) -> Option<bool>) -> Vec<bool> {
    let mut fog: Vec<Option<bool>> = (0..n * n)
        .map(|i| {
            if drawn[i] == Ground::Wall {
                None
            } else {
                verdict(i)
            }
        })
        .collect();
    let mut queue: VecDeque<usize> = (0..n * n).filter(|&i| fog[i].is_some()).collect();
    while let Some(i) = queue.pop_front() {
        let (col, row) = (i % n, i / n);
        let next = [
            (col > 0).then(|| i - 1),
            (col + 1 < n).then(|| i + 1),
            (row > 0).then(|| i - n),
            (row + 1 < n).then(|| i + n),
        ];
        for j in next.into_iter().flatten() {
            if fog[j].is_none() && (drawn[j] == Ground::Wall || drawn[j] == drawn[i]) {
                fog[j] = fog[i];
                queue.push_back(j);
            }
        }
    }
    fog.into_iter().map(|f| f.unwrap_or(true)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use moba_core::map::Objective;
    use moba_core::unit::{MinionState, MonsterState, WardState};
    use moba_core::{Game, GameConfig, Lane, Seat, UnitId};

    /// The number in attribute `name` of an SVG element written on one line.
    fn attr(line: &str, name: &str) -> f32 {
        let start = line.find(&format!(" {name}=\"")).unwrap() + name.len() + 3;
        let len = line[start..].find('"').unwrap();
        line[start..start + len].parse().unwrap()
    }

    /// Adds a copy of `like` as a new unit of another kind at `pos`.
    fn add_unit(g: &mut Game, like: UnitId, kind: UnitKind, pos: Vec2) {
        let mut u = g.unit(like).unwrap().clone();
        u.id = UnitId(g.units.last().unwrap().id.0 + 1);
        (u.kind, u.pos) = (kind, pos);
        g.units.push(u);
    }

    /// A Blue stealth ward, and a stack of three Blue minions just below it, right
    /// where Blue's top laner stands.
    #[test]
    fn champions_leave_wards_and_minions_in_sight() {
        let mut g = Game::new(GameConfig::sandbox(0));
        let gravel = g.champion_id(Seat(0));
        let at = Vec2::new(6000.0, 6000.0);
        g.units.iter_mut().find(|u| u.id == gravel).unwrap().pos = at;
        let ward = WardState {
            kind: WardKind::Stealth,
            owner: Seat(0),
            expires_at: None,
        };
        add_unit(&mut g, gravel, UnitKind::Ward(ward), at);
        for _ in 0..3 {
            let minion = MinionState::new(MinionKind::Melee, Lane::Mid);
            add_unit(
                &mut g,
                gravel,
                UnitKind::Minion(minion),
                at + Vec2::new(0.0, -60.0),
            );
        }
        let svg = render_state_svg(&g);
        let mut others = Vec::new();
        for line in svg.lines() {
            if line.contains(r#"class="ward""#) {
                let (x, y) = px(at);
                others.push([x - WARD_R, y - WARD_R, x + WARD_R, y + WARD_R]);
            } else if line.contains(r#"class="minion""#) {
                let (x, y, r) = (attr(line, "cx"), attr(line, "cy"), attr(line, "r"));
                assert_eq!(r, MINION_STACK_R);
                others.push([x - r, y - r, x + r, y + r]);
            }
        }
        assert_eq!(others.len(), 2, "one ward and one stack");
        let champions: Vec<&str> = svg
            .lines()
            .filter(|l| l.contains(r#"class="champion""#))
            .collect();
        assert_eq!(champions.len(), 10);
        for line in champions {
            let (x, y) = (attr(line, "cx"), attr(line, "cy"));
            let r = CHAMPION_R + 0.75;
            let b = [
                x - CHAMPION_BAR_W / 2.0,
                y - r - HP_GAP - HP_HEIGHT,
                x + CHAMPION_BAR_W / 2.0,
                y + r,
            ];
            for o in &others {
                let apart = b[2] <= o[0] || o[2] <= b[0] || b[3] <= o[1] || o[3] <= b[1];
                assert!(apart, "champion at ({x}, {y}) covers {o:?}");
            }
        }
    }

    /// Blue's top laner 45 units off the middle of a long wall edge, with a ward on its
    /// spot: every champion marker, its outline included, stays clear of every drawn
    /// wall, outline included.
    #[test]
    fn champion_markers_stay_off_walls() {
        let mut g = Game::new(GameConfig::sandbox(0));
        let map = g.map.clone();
        let edges = |w: &Vec<Vec2>| {
            let w = w.clone();
            (0..w.len()).map(move |i| (w[i], w[(i + 1) % w.len()]))
        };
        let at = (map.walls.iter().flat_map(edges))
            .filter(|(a, b)| a.distance(*b) >= 400.0)
            .find_map(|(a, b)| {
                let d = (b - a).normalized();
                let n = Vec2::new(-d.y, d.x);
                let mid = (a + b) * 0.5;
                [n, n * -1.0].into_iter().find_map(|n| {
                    let open = |k: f32| map.grid.is_walkable(mid + n * k);
                    (open(45.0) && open(300.0) && !open(-60.0)).then_some(mid + n * 45.0)
                })
            })
            .unwrap();
        let gravel = g.champion_id(Seat(0));
        g.units.iter_mut().find(|u| u.id == gravel).unwrap().pos = at;
        let ward = WardState {
            kind: WardKind::Stealth,
            owner: Seat(0),
            expires_at: None,
        };
        add_unit(&mut g, gravel, UnitKind::Ward(ward), at);
        let svg = render_state_svg(&g);
        let reach = (CHAMPION_R + 0.75 + 1.5) * SCALE;
        let mut champions = 0;
        for line in svg.lines().filter(|l| l.contains(r#"class="champion""#)) {
            let (x, y) = (attr(line, "cx"), attr(line, "cy"));
            let c = Vec2::new(x * SCALE, MAP_SIZE - y * SCALE);
            for w in &map.walls {
                assert!(
                    !inside_polygon(c, w),
                    "champion at ({x}, {y}) inside a wall"
                );
                for (a, b) in edges(w) {
                    let d = c.distance_to_segment(a, b);
                    assert!(d >= reach - 0.01, "champion at ({x}, {y}) {d} from a wall");
                }
            }
            champions += 1;
        }
        assert_eq!(champions, 10);
    }

    /// A sample whose grid cell disagrees with the drawing takes the answer of the
    /// nearest answered sample drawn the same, whatever lies nearer: the open one
    /// (row 0, column 1) that of the seen open ground beside it, the bush one (row 0,
    /// column 2) that of the hidden bush beside it. Walls take the nearer side's.
    #[test]
    fn settle_fog_follows_the_drawing() {
        use Ground::{Bush, Open, Wall};
        let b = Bush(0);
        #[rustfmt::skip]
        let drawn = [
            Open, Open, b, b,
            Wall, Wall, Wall, Wall,
            Wall, Wall, Wall, Wall,
            Open, Open, Open, Open,
        ];
        let verdict = |i: usize| match i {
            0 => Some(false),
            1 | 2 => None,
            3 | 12..=15 => Some(true),
            _ => unreachable!("walls are never asked"),
        };
        #[rustfmt::skip]
        let fogged = [
            false, false, true, true,
            false, false, true, true,
            true, true, true, true,
            true, true, true, true,
        ];
        assert_eq!(settle_fog(&drawn, 4, verdict), fogged);
    }

    /// Blue's top laner just outside the bush farthest from any wall sees all around
    /// it: the fog covers the bush exactly as drawn, and none of the open ground in
    /// sight around it, whatever the grid's cells there hold.
    #[test]
    fn fog_covers_a_hidden_bush_as_drawn() {
        let mut g = Game::new(GameConfig::sandbox(0));
        let map = g.map.clone();
        // How far the walls keep from a box, roughly.
        let clearance = |b: [f32; 4]| {
            let centre = Vec2::new(b[0] + b[2], b[1] + b[3]) * 0.5;
            let edges =
                (map.walls.iter()).flat_map(|w| (0..w.len()).map(|i| (w[i], w[(i + 1) % w.len()])));
            let near = edges.map(|(a, b)| centre.distance_to_segment(a, b));
            near.fold(f32::MAX, f32::min) - centre.distance(Vec2::new(b[0], b[1]))
        };
        let bush = (map.bushes.iter())
            .max_by(|a, b| {
                let (ca, cb) = (clearance(bounds(&a.polygon)), clearance(bounds(&b.polygon)));
                ca.total_cmp(&cb)
            })
            .unwrap();
        let b = bounds(&bush.polygon);
        let at = Vec2::new((b[0] + b[2]) / 2.0, b[1] - 150.0);
        assert!(map.grid.is_walkable(at) && map.grid.bush_at(at).is_none());
        let gravel = g.champion_id(Seat(0));
        g.units.iter_mut().find(|u| u.id == gravel).unwrap().pos = at;
        g.tick();
        let fogged = fog_samples(&g, Team::Blue);
        let n = (MAP_SIZE / FOG_CELL) as usize;
        let (mut inside, mut outside) = (0, 0);
        for (i, &f) in fogged.iter().enumerate() {
            let p = Vec2::new((i % n) as f32 + 0.5, (i / n) as f32 + 0.5) * FOG_CELL;
            let near = b[0] - 60.0 <= p.x && p.x <= b[2] + 60.0;
            if !near || p.y < b[1] - 60.0 || p.y > b[3] + 60.0 {
                continue;
            }
            if inside_polygon(p, &bush.polygon) {
                assert!(f, "{p:?} in the bush is shaded");
                inside += 1;
            } else if map.grid.line_of_sight(at, p) {
                assert!(!f, "{p:?} in sight outside the bush is clear");
                outside += 1;
            }
        }
        assert!(
            inside > 100 && outside > 100,
            "{inside} inside, {outside} outside"
        );
    }

    /// The fog's mask takes the walls out of the fog, then puts every bush back with
    /// its outline, so a hidden bush drawn over a wall's edge is shaded all over.
    #[test]
    fn fog_mask_shades_bushes_drawn_over_walls() {
        let g = Game::new(GameConfig::sandbox(0));
        let svg = render_state_svg(&g);
        let start = svg.find(r#"<mask id="fog-mask""#).unwrap();
        let mask = &svg[start..start + svg[start..].find("</mask>").unwrap()];
        let polygons: Vec<&str> = mask.lines().filter(|l| l.starts_with("<polygon")).collect();
        let (walls, bushes) = (g.map.walls.len(), g.map.bushes.len());
        assert_eq!(polygons.len(), walls + bushes);
        assert!(
            polygons[..walls]
                .iter()
                .all(|l| l.contains(r#"fill="black""#))
        );
        for l in &polygons[walls..] {
            let outline = format!(r#"stroke="white" stroke-width="{BUSH_EDGE_WIDTH}""#);
            assert!(l.contains(r#"fill="white""#) && l.contains(&outline), "{l}");
        }
    }

    /// The fog lies under every unit, so units Blue sees are drawn crisp, and units
    /// it does not see (Red's champions in their fountain) are faded instead.
    #[test]
    fn fog_lies_under_units_and_hidden_units_fade() {
        let g = Game::new(GameConfig::sandbox(0));
        let svg = render_state_svg(&g);
        let fog = svg.find(r#"class="fog""#).unwrap();
        let first_unit = svg.find(r#"class="champion""#).unwrap();
        assert!(fog < first_unit);
        assert_eq!(
            svg.matches(&format!(r#"<g opacity="{HIDDEN_OPACITY}">"#))
                .count(),
            5
        );
    }

    /// The only pit-coloured discs in a state image are living epic monsters: an empty
    /// pit shows its floor alone, and a hidden Ember is one faded disc rather than a
    /// bullseye over a pit marker. The map image marks both pits.
    #[test]
    fn state_svg_draws_pits_as_discs_only_with_their_monsters() {
        let pit_discs = |svg: &str| {
            PIT_COLORS.map(|c| {
                let fill = format!(r#"fill="{c}""#);
                (svg.lines())
                    .filter(|l| l.contains("<circle") && l.contains(&fill))
                    .filter(|l| !l.contains("fill-opacity"))
                    .count()
            })
        };
        let mut g = Game::new(GameConfig::sandbox(0));
        assert_eq!(pit_discs(&render_map_svg(&g.map)), [1, 1]);
        assert_eq!(pit_discs(&render_state_svg(&g)), [0, 0]);
        let pit = g.map.pit(Objective::Ember);
        let ember = MonsterState::new(MonsterKind::Ember, None, pit);
        let like = g.champion_id(Seat(0));
        add_unit(&mut g, like, UnitKind::Monster(ember), pit);
        let u = g.units.last_mut().unwrap();
        (u.team, u.visible_to) = (None, [false; 2]);
        let svg = render_state_svg(&g);
        assert_eq!(pit_discs(&svg), [1, 0]);
    }

    #[test]
    fn state_svg_draws_champions_structures_and_fog() {
        let g = Game::new(GameConfig::sandbox(0));
        let svg = render_state_svg(&g);
        assert!(svg.starts_with("<svg") && svg.ends_with("</svg>\n"));
        assert_eq!(svg.matches(r#"class="champion""#).count(), 10);
        assert_eq!(svg.matches(r#"class="structure""#).count(), 30);
        assert_eq!(svg.matches(r#"class="fog""#).count(), 1);
        // Every champion and every structure has an HP bar.
        assert_eq!(svg.matches(r#"class="hp""#).count(), 40);
    }

    #[test]
    fn state_svg_greys_destroyed_structures_and_names_the_dead() {
        let mut g = Game::new(GameConfig::sandbox(0));
        let tower = g
            .units
            .iter()
            .position(|u| matches!(&u.kind, UnitKind::Structure(st) if matches!(st.kind, StructureKind::Tower { .. })))
            .unwrap();
        g.units[tower].alive = false;
        let gravel = g.champion_id(moba_core::Seat(5));
        g.units.iter_mut().find(|u| u.id == gravel).unwrap().alive = false;
        let svg = render_state_svg(&g);
        assert_eq!(svg.matches(r#"class="champion""#).count(), 9);
        assert_eq!(svg.matches(r#"class="structure""#).count(), 30);
        assert_eq!(svg.matches(&format!(r#"fill="{RUBBLE}""#)).count(), 1);
        assert_eq!(svg.matches(r#"class="hp""#).count(), 38);
        assert!(svg.contains("dead: Red Gravel</text>"));
    }

    #[test]
    fn svg_has_all_structures() {
        let svg = render_map_svg(&MapData::standard());
        assert!(svg.starts_with("<svg"));
        assert_eq!(svg.matches(r#"class="structure""#).count(), 30);
    }
}
