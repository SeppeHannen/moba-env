//! SVG rendering of a `MapData` (1 px = 10 units, y flipped so Blue is bottom-left).

use moba_core::Team;
use moba_core::Vec2;
use moba_core::map::{CampKind, MAP_SIZE, MapData, StructureKind};
use std::fmt::Write;

const SCALE: f32 = 10.0;
const SIZE: f32 = MAP_SIZE / SCALE;

const GROUND: &str = "#7a8a5c";
const RIVER: &str = "#4f86a8";
const WALL: &str = "#23261f";
const WALL_EDGE: &str = "#3a3f33";
const BUSH: &str = "#3f8a35";
const BUSH_EDGE: &str = "#2b6224";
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
    let _ = writeln!(
        s,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{SIZE}" height="{SIZE}" viewBox="0 0 {SIZE} {SIZE}" font-family="Helvetica, Arial, sans-serif">"#
    );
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
            r#"<polygon points="{}" fill="{WALL_EDGE}" stroke="{WALL_EDGE}" stroke-width="3" stroke-linejoin="round"/>"#,
            points(wall)
        );
    }
    for wall in &map.walls {
        let _ = writeln!(s, r#"<polygon points="{}" fill="{WALL}"/>"#, points(wall));
    }
    for bush in &map.bushes {
        let _ = writeln!(
            s,
            r#"<polygon points="{}" fill="{BUSH}" stroke="{BUSH_EDGE}" stroke-width="1.5" stroke-linejoin="round"/>"#,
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

    for (pit, color) in map.pits.iter().zip(PIT_COLORS) {
        let (x, y) = px(*pit);
        let _ = writeln!(
            s,
            r#"<circle cx="{x:.1}" cy="{y:.1}" r="9" fill="{color}" stroke="{HALO}" stroke-width="1.5"/>"#
        );
    }

    for camp in &map.camps {
        let (x, y) = px(camp.pos);
        let buff = matches!(camp.kind, CampKind::Haste | CampKind::Fury);
        let _ = writeln!(
            s,
            r#"<circle cx="{x:.1}" cy="{y:.1}" r="{}" fill="{CAMP}" fill-opacity="0.25" stroke="{CAMP}" stroke-width="1.5"/>"#,
            if buff { 26 } else { 22 }
        );
        for off in &camp.monster_offsets {
            let (mx, my) = px(camp.pos + *off);
            let _ = writeln!(
                s,
                r#"<circle cx="{mx:.1}" cy="{my:.1}" r="{}" fill="{CAMP}" stroke="{HALO}" stroke-width="1"/>"#,
                if buff { 7.0 } else { 4.5 }
            );
        }
    }

    for st in &map.structures {
        let (x, y) = px(st.pos);
        let c = team_color(st.team);
        let attrs = format!(r#"class="structure" fill="{c}" stroke="{LABEL}" stroke-width="2""#);
        let _ = match st.kind {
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

    // Labels for named places; structures are identified by their shapes, and a
    // landmark sharing a spot with an earlier one is not labelled twice. Camp and pit
    // labels sit clear of their markers. Each label takes the first candidate position
    // that does not overlap an earlier label.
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

    s.push_str("</svg>\n");
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn svg_has_all_structures() {
        let svg = render_map_svg(&MapData::standard());
        assert!(svg.starts_with("<svg"));
        assert_eq!(svg.matches(r#"class="structure""#).count(), 30);
    }
}
