pub type Tick = u32;
pub const TICKS_PER_SEC: u32 = 20;
pub const DT: f32 = 0.05;

/// Converts seconds to ticks, rounding to the nearest tick.
pub fn secs(s: f32) -> Tick {
    (s * TICKS_PER_SEC as f32 + 0.5).floor() as Tick
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Team {
    Blue,
    Red,
}

impl Team {
    pub const ALL: [Team; 2] = [Team::Blue, Team::Red];

    pub fn other(self) -> Team {
        match self {
            Team::Blue => Team::Red,
            Team::Red => Team::Blue,
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Lane {
    Top,
    Mid,
    Bot,
}

impl Lane {
    pub const ALL: [Lane; 3] = [Lane::Top, Lane::Mid, Lane::Bot];

    pub fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Role {
    Top,
    Jungle,
    Mid,
    Bot,
    Support,
}

impl Role {
    pub const ALL: [Role; 5] = [Role::Top, Role::Jungle, Role::Mid, Role::Bot, Role::Support];

    pub fn index(self) -> usize {
        self as usize
    }
}

/// A champion seat: 0-4 are Blue, 5-9 are Red, in `Role::ALL` order within a team.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Seat(pub u8);

impl Seat {
    pub const ALL: [Seat; 10] = [
        Seat(0),
        Seat(1),
        Seat(2),
        Seat(3),
        Seat(4),
        Seat(5),
        Seat(6),
        Seat(7),
        Seat(8),
        Seat(9),
    ];

    pub fn team(self) -> Team {
        if self.0 < 5 { Team::Blue } else { Team::Red }
    }

    pub fn role(self) -> Role {
        Role::ALL[(self.0 % 5) as usize]
    }

    pub fn of(team: Team, role: Role) -> Seat {
        Seat(team.index() as u8 * 5 + role.index() as u8)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct UnitId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Slot {
    Q,
    W,
    E,
    R,
}

impl Slot {
    pub fn index(self) -> usize {
        self as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn secs_rounds_to_ticks() {
        assert_eq!(secs(1.0), 20);
        assert_eq!(secs(0.75), 15);
        assert_eq!(secs(0.0), 0);
    }
    #[test]
    fn seat_team_and_role() {
        assert_eq!(Seat(0).team(), Team::Blue);
        assert_eq!(Seat(4).role(), Role::Support);
        assert_eq!(Seat(7).team(), Team::Red);
        assert_eq!(Seat(7).role(), Role::Mid);
        assert_eq!(Seat::of(Team::Red, Role::Jungle), Seat(6));
    }
}
