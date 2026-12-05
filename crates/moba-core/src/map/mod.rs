pub mod grid;
pub mod path;

pub use grid::{BushId, NavGrid};
pub use path::find_path;

use crate::math::Vec2;

pub const MAP_SIZE: f32 = 12000.0;
pub const CELL: f32 = 50.0;
pub const GRID_W: usize = 240;

/// Reflects a point across the map's anti-diagonal (Blue to Red).
pub fn mirror(p: Vec2) -> Vec2 {
    Vec2::new(MAP_SIZE - p.y, MAP_SIZE - p.x)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mirror_is_involution() {
        let p = Vec2::new(1234.0, 567.0);
        assert_eq!(mirror(mirror(p)), p);
    }
}
