use std::ops::{Add, Div, Mul, Neg, Sub};

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}

impl Vec2 {
    pub const ZERO: Vec2 = Vec2 { x: 0.0, y: 0.0 };

    pub fn new(x: f32, y: f32) -> Vec2 {
        Vec2 { x, y }
    }

    pub fn dot(self, o: Vec2) -> f32 {
        self.x * o.x + self.y * o.y
    }

    pub fn length_sq(self) -> f32 {
        self.dot(self)
    }

    pub fn length(self) -> f32 {
        self.length_sq().sqrt()
    }

    pub fn distance_sq(self, o: Vec2) -> f32 {
        (self - o).length_sq()
    }

    pub fn distance(self, o: Vec2) -> f32 {
        (self - o).length()
    }

    /// Unit vector in the same direction; the zero vector maps to zero.
    pub fn normalized(self) -> Vec2 {
        let len = self.length();
        if len > 0.0 { self / len } else { Vec2::ZERO }
    }

    /// This vector, shortened to length `max` if it is longer. Finite for every finite
    /// vector: one too long to square in `f32` is scaled down by its largest
    /// component first.
    pub fn clamp_length(self, max: f32) -> Vec2 {
        let len = self.length();
        if len.is_infinite() {
            // `self` is `unit * largest`, so its length is `largest * unit.length()`.
            let largest = self.x.abs().max(self.y.abs());
            let unit = self / largest;
            let scale = max / unit.length();
            return if largest > scale { unit * scale } else { self };
        }
        if len > max && len > 0.0 {
            self * (max / len)
        } else {
            self
        }
    }

    /// Moves toward `target` by at most `max_step`, never overshooting.
    pub fn move_towards(self, target: Vec2, max_step: f32) -> Vec2 {
        let delta = target - self;
        if delta.length() <= max_step {
            target
        } else {
            self + delta.normalized() * max_step
        }
    }

    pub fn distance_to_segment(self, a: Vec2, b: Vec2) -> f32 {
        let ab = b - a;
        let len_sq = ab.length_sq();
        if len_sq <= 0.0 {
            return self.distance(a);
        }
        let t = ((self - a).dot(ab) / len_sq).clamp(0.0, 1.0);
        self.distance(a + ab * t)
    }
}

impl Add for Vec2 {
    type Output = Vec2;
    fn add(self, o: Vec2) -> Vec2 {
        Vec2::new(self.x + o.x, self.y + o.y)
    }
}

impl Sub for Vec2 {
    type Output = Vec2;
    fn sub(self, o: Vec2) -> Vec2 {
        Vec2::new(self.x - o.x, self.y - o.y)
    }
}

impl Neg for Vec2 {
    type Output = Vec2;
    fn neg(self) -> Vec2 {
        Vec2::new(-self.x, -self.y)
    }
}

impl Mul<f32> for Vec2 {
    type Output = Vec2;
    fn mul(self, k: f32) -> Vec2 {
        Vec2::new(self.x * k, self.y * k)
    }
}

impl Div<f32> for Vec2 {
    type Output = Vec2;
    fn div(self, k: f32) -> Vec2 {
        Vec2::new(self.x / k, self.y / k)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn normalized_zero_is_zero() {
        assert_eq!(Vec2::ZERO.normalized(), Vec2::ZERO);
    }
    #[test]
    fn distance_345() {
        assert_eq!(Vec2::new(0.0, 0.0).distance(Vec2::new(3.0, 4.0)), 5.0);
    }
    #[test]
    fn move_towards_does_not_overshoot() {
        let p = Vec2::new(0.0, 0.0).move_towards(Vec2::new(10.0, 0.0), 25.0);
        assert_eq!(p, Vec2::new(10.0, 0.0));
    }
    #[test]
    fn clamp_length_stays_finite_up_to_f32_max() {
        for v in [
            Vec2::new(f32::MAX, f32::MAX),
            Vec2::new(-f32::MAX, 3.0e38),
            Vec2::new(0.0, -f32::MAX),
            Vec2::new(2.0e19, 1.0e19),
        ] {
            let c = v.clamp_length(400.0);
            assert!((c.length() - 400.0).abs() < 0.01, "{v:?} -> {c:?}");
            assert!(c.dot(v) > 0.0, "{v:?} -> {c:?} keeps the direction");
        }
        assert_eq!(Vec2::new(3.0, 4.0).clamp_length(400.0), Vec2::new(3.0, 4.0));
        assert_eq!(
            Vec2::new(300.0, 400.0).clamp_length(50.0),
            Vec2::new(30.0, 40.0)
        );
    }

    /// A vector too long to square in `f32` comes back unchanged when it is no longer
    /// than `max`, and is shortened to `max` when it is longer.
    #[test]
    fn clamp_length_keeps_a_vector_too_long_to_square_that_is_within_max() {
        for (v, max) in [
            (Vec2::new(2.0e19, 0.0), f32::MAX),
            (Vec2::new(2.0e19, 1.0e19), 3.0e19),
            (Vec2::new(-1.0e30, 1.0e30), 2.0e30),
        ] {
            assert_eq!(v.clamp_length(max), v, "{v:?} within {max}");
        }
        let c = Vec2::new(2.0e19, 1.0e19).clamp_length(2.0e19);
        assert!(((c / 1.0e19).length() - 2.0).abs() < 1e-5, "{c:?}");
    }

    /// Zero lengths make no NaN: the zero vector clamps to itself, a zero `max` gives
    /// the zero vector, and a segment whose ends meet measures to that point.
    #[test]
    fn clamp_length_and_segments_handle_zero_lengths() {
        assert_eq!(Vec2::ZERO.clamp_length(100.0), Vec2::ZERO);
        assert_eq!(Vec2::ZERO.clamp_length(0.0), Vec2::ZERO);
        assert_eq!(Vec2::new(3.0, 4.0).clamp_length(0.0), Vec2::ZERO);
        let a = Vec2::new(1.0, 1.0);
        assert_eq!(Vec2::new(4.0, 5.0).distance_to_segment(a, a), 5.0);
        assert_eq!(a.distance_to_segment(a, a), 0.0);
    }

    #[test]
    fn distance_to_segment_perpendicular() {
        assert_eq!(
            Vec2::new(5.0, 3.0).distance_to_segment(Vec2::new(0.0, 0.0), Vec2::new(10.0, 0.0)),
            3.0
        );
    }
}
