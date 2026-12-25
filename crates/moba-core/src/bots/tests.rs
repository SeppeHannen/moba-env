use super::driver::{BotSeats, due};
use super::shop::{build, completed};
use super::*;
use crate::game::{Game, GameConfig};
use crate::items::ItemSlot;
use crate::map::{StructureKind, TowerTier};
use crate::math::Vec2;
use crate::orders::Reject;
use crate::types::{Lane, Role, TICKS_PER_SEC, Team, secs};
use crate::unit::UnitKind;
use std::sync::OnceLock;

/// Bots decide every half second, the default `moba run` (Task 16) will use.
const EVERY: u32 = 10;
/// The recorded match runs well past Titan's first spawn at 20:00, which junglers
/// call once they reach level 11.
const RECORD_SECS: u32 = 1800;
/// The early game most checks cover.
const FIFTEEN_MIN: usize = 900;

/// One seat at one moment of the recorded game.
#[derive(Clone, Copy, Debug)]
struct Sample {
    pos: Vec2,
    alive: bool,
    gold: f32,
    skill_points: u8,
    items: [Option<ItemSlot>; 6],
}

/// The first `RECORD_SECS` of a default bot match (all of it, if it ends sooner),
/// sampled every second.
struct Recording {
    outcome: Option<crate::Outcome>,
    /// `samples[s][seat]`: the seat at `s` seconds.
    samples: Vec<[Sample; 10]>,
    /// Per team: the second by which its jungler first cleared the first spawn of a
    /// camp in its jungle, credited with the kill of every monster in it.
    jungler_first_clear_secs: [Option<usize>; 2],
    /// Per team: the tick of its first Objective ping at the Titan pit, and the
    /// first tick one of its champions held `TakeObjective(Titan)`.
    titan_called: [Option<Tick>; 2],
    titan_taken: [Option<Tick>; 2],
    /// Commands issued and rejected over the whole recording.
    issued: [u32; 10],
    rejects: Vec<(Tick, Seat, Command, Reject)>,
}

/// Played once and shared by the tests that read it.
fn recording() -> &'static Recording {
    static RECORDING: OnceLock<Recording> = OnceLock::new();
    RECORDING.get_or_init(|| record(RECORD_SECS))
}

fn record(secs_to_play: u32) -> Recording {
    let mut game = Game::new(GameConfig::default());
    let mut seats = BotSeats::new(&game, EVERY);
    let first_spawn = secs(game.balance().jungle.camp_first_spawn_secs);
    let mut samples = Vec::new();
    let mut jungler_first_clear_secs = [None; 2];
    // Per camp: the seat credited with each monster of it killed so far, `None` when
    // no seat (a minion or tower made the kill) or more than one seat was credited
    // with a monster kill that tick.
    let mut killed_by: Vec<Vec<Option<Seat>>> = vec![Vec::new(); game.map.camps.len()];
    let mut titan_taken = [None; 2];
    loop {
        for seat in Seat::ALL {
            let taking =
                game.champion_state(seat).order == StandingOrder::TakeObjective(Objective::Titan);
            let first = &mut titan_taken[seat.team().index()];
            if taking && first.is_none() {
                *first = Some(game.tick);
            }
        }
        if game.tick.is_multiple_of(TICKS_PER_SEC) {
            let s = samples.len();
            samples.push(Seat::ALL.map(|seat| {
                let u = game.champion(seat);
                let c = game.champion_state(seat);
                Sample {
                    pos: u.pos,
                    alive: u.alive,
                    gold: c.gold,
                    skill_points: c.skill_points,
                    items: c.items,
                }
            }));
            for (camp, spec) in game.map.camps.iter().enumerate() {
                // A respawn is scheduled once the last monster of a spawned camp dies.
                let cleared = game.jungle.camp_spawn_at[camp].is_some_and(|t| t > first_spawn);
                let jungler = Some(Seat::of(spec.side, Role::Jungle));
                let by = &killed_by[camp];
                let by_jungler =
                    by.len() == spec.monster_offsets.len() && by.iter().all(|&k| k == jungler);
                let first = &mut jungler_first_clear_secs[spec.side.index()];
                if cleared && by_jungler && first.is_none() {
                    *first = Some(s);
                }
            }
            if s as u32 == secs_to_play {
                break;
            }
        }
        if game.outcome.is_some() {
            break;
        }
        let monsters: Vec<(UnitId, usize)> = (game.units.iter())
            .filter(|u| u.alive)
            .filter_map(|u| match &u.kind {
                UnitKind::Monster(m) => m.camp.map(|c| (u.id, c.0 as usize)),
                _ => None,
            })
            .collect();
        let kills = |g: &Game| Seat::ALL.map(|s| g.champion_state(s).log.monster_kills);
        let before = kills(&game);
        seats.decide(&mut game);
        game.tick();
        let after = kills(&game);
        let credited: Vec<Seat> = (Seat::ALL.into_iter())
            .filter(|s| after[s.0 as usize] > before[s.0 as usize])
            .collect();
        let by = match credited[..] {
            [seat] => Some(seat),
            _ => None,
        };
        for (id, camp) in monsters {
            if !game.unit(id).is_some_and(|u| u.alive) {
                killed_by[camp].push(by);
            }
        }
    }
    let mut titan_called = [None; 2];
    let pit = game.map.pit(Objective::Titan);
    for p in &game.pings {
        let first = &mut titan_called[p.seat.team().index()];
        let at_titan = p.kind == PingKind::Objective && p.pos.distance(pit) <= CALL_PIT_RADIUS;
        if at_titan && first.is_none() {
            *first = Some(p.tick);
        }
    }
    Recording {
        outcome: game.outcome,
        samples,
        jungler_first_clear_secs,
        titan_called,
        titan_taken,
        issued: seats.issued,
        rejects: seats.rejects,
    }
}

fn laners() -> impl Iterator<Item = (Seat, Lane)> {
    Seat::ALL.into_iter().filter_map(|s| match s.role() {
        Role::Top => Some((s, Lane::Top)),
        Role::Mid => Some((s, Lane::Mid)),
        Role::Bot => Some((s, Lane::Bot)),
        Role::Jungle | Role::Support => None,
    })
}

/// Distance along `lane` to its point nearest `p`, and how far `p` is from it.
fn on_lane(lane: &[Vec2], p: Vec2) -> (f32, f32) {
    let (mut best, mut walked) = ((0.0, f32::INFINITY), 0.0);
    for w in lane.windows(2) {
        let d = p.distance_to_segment(w[0], w[1]);
        if d < best.1 {
            let ab = w[1] - w[0];
            let t = ((p - w[0]).dot(ab) / ab.length_sq()).clamp(0.0, 1.0);
            best = (walked + ab.length() * t, d);
        }
        walked += w[0].distance(w[1]);
    }
    best
}

#[test]
fn bot_key_uses_the_documented_domain() {
    assert_eq!(bot_key(Seat(3), 7), derive_seed(7, "moba/bot/3"));
}

#[test]
fn laners_reach_lane_by_90s() {
    let r = recording();
    let map = MapData::standard();
    for (seat, lane) in laners() {
        let team = seat.team();
        let pts = &map.lanes[team.index()][lane.index()];
        let outer = map.structures.iter().find(|s| {
            s.team == team
                && s.kind
                    == StructureKind::Tower {
                        lane,
                        tier: TowerTier::Outer,
                    }
        });
        let (outer_at, _) = on_lane(pts, outer.unwrap().pos);
        let me = r.samples[90][seat.0 as usize];
        let (at, off) = on_lane(pts, me.pos);
        assert!(me.alive, "{seat:?}");
        assert!(
            off < 800.0,
            "{seat:?} is {off} from its lane at {:?}",
            me.pos
        );
        assert!(
            at > outer_at - 1000.0,
            "{seat:?} is {} behind its outer tower",
            outer_at - at
        );
    }
}

#[test]
fn jungler_clears_first_camp_by_150s() {
    let r = recording();
    for team in Team::ALL {
        let cleared = r.jungler_first_clear_secs[team.index()];
        assert!(cleared.is_some_and(|s| s <= 150), "{team:?}: {cleared:?}");
    }
}

#[test]
fn support_stays_near_bot_laner() {
    let r = recording();
    for team in Team::ALL {
        let (bot, support) = (Seat::of(team, Role::Bot), Seat::of(team, Role::Support));
        let mut gaps: Vec<f32> = r.samples[120..=600]
            .iter()
            .map(|s| (s[bot.0 as usize], s[support.0 as usize]))
            .filter(|(b, s)| b.alive && s.alive)
            .map(|(b, s)| b.pos.distance(s.pos))
            .collect();
        gaps.sort_by(f32::total_cmp);
        let median = gaps[gaps.len() / 2];
        assert!(median < 1200.0, "{team:?}: median {median}");
    }
}

#[test]
fn scripted_builds_fit_six_slots_after_combining_ingredients() {
    let balance = Balance::default();
    for seat in Seat::ALL {
        let kind = ChampionKind::for_role(seat.role());
        let mut items = [None; crate::items::SLOTS];
        for &goal in build(kind) {
            items = crate::items::Purchase::quote(&balance, items, goal)
                .complete(&balance, f32::INFINITY)
                .unwrap();
        }
        assert!(items.iter().all(Option::is_some));
        assert_eq!(next_item(kind, &items), None);
    }
}

#[test]
fn bots_skip_ingredients_consumed_by_upgrades() {
    let mut items = [None; crate::items::SLOTS];
    items[0] = Some(ItemSlot {
        id: ItemId::SpiritCharm,
        count: 1,
    });
    assert_eq!(next_item(ChampionKind::Mender, &items), Some(ItemId::Boots));
    items[0] = Some(ItemSlot {
        id: ItemId::BastionPlate,
        count: 1,
    });
    assert!(completed(&items, ItemId::VitalityGem));
    assert!(completed(&items, ItemId::PaddedVest));
    assert!(!completed(&items, ItemId::WovenCloak));
}

#[test]
fn bots_spend_gold_on_their_starter_by_10min_and_first_big_item_by_15min() {
    let r = recording();
    let b = Balance::default();
    for seat in Seat::ALL {
        let me = r.samples[600][seat.0 as usize];
        let owned = |id: ItemId| completed(&me.items, id);
        let build = build(ChampionKind::for_role(seat.role()));
        assert!(owned(build[0]), "{seat:?}: {:?}", me.items);
        // Not sitting on gold: never far beyond the price of the next item.
        let next = build.iter().find(|&&id| !owned(id)).unwrap();
        let limit = b.item(*next).cost + 800.0;
        assert!(me.gold < limit, "{seat:?}: {} gold, next {next:?}", me.gold);
        // The first big item follows the starter by 15 minutes.
        let later = r.samples[FIFTEEN_MIN][seat.0 as usize];
        let has = later.items.iter().flatten().any(|s| s.id == build[1]);
        assert!(has, "{seat:?} at 15 min: {:?}", later.items);
    }
}

#[test]
fn bots_level_abilities() {
    let r = recording();
    for seat in Seat::ALL {
        let mut unspent = 0;
        for (s, sample) in r.samples[..=FIFTEEN_MIN].iter().enumerate() {
            unspent = if sample[seat.0 as usize].skill_points > 0 {
                unspent + 1
            } else {
                0
            };
            assert!(
                unspent <= 10,
                "{seat:?} has held a point for {unspent} s at {s} s"
            );
        }
    }
}

/// Count every command through 30 minutes or the destruction of a core.
/// Long standing orders can produce few commands, so keep a per-seat sample floor.
#[test]
fn bot_reject_rate_under_5pct() {
    let r = recording();
    let seconds = match r.outcome {
        Some(end) => {
            assert_eq!(end.reason, crate::EndReason::CoreDestroyed);
            end.tick / TICKS_PER_SEC
        }
        None => RECORD_SECS,
    };
    assert!(seconds >= FIFTEEN_MIN as u32);
    assert_eq!(r.samples.len(), seconds as usize + 1);
    for seat in Seat::ALL {
        let issued = r.issued[seat.0 as usize];
        let rejected: Vec<_> = r.rejects.iter().filter(|r| r.1 == seat).collect();
        assert!(issued >= 50, "{seat:?} issued only {issued} commands");
        let rate = rejected.len() as f32 / issued as f32;
        assert!(
            rate < 0.05,
            "{seat:?}: {} of {issued} rejected: {:?}",
            rejected.len(),
            &rejected[..rejected.len().min(10)]
        );
    }
}

#[test]
fn bots_take_titan_after_a_call() {
    let r = recording();
    let taken = Team::ALL.into_iter().any(|team| {
        let t = team.index();
        matches!((r.titan_called[t], r.titan_taken[t]), (Some(c), Some(k)) if k >= c)
    });
    assert!(
        taken,
        "Titan called at {:?}, taken at {:?}",
        r.titan_called, r.titan_taken
    );
}

/// Three Blue bots fight Ember with `TakeObjective`, after the ping that called them
/// has lapsed, and one of them is below `JOIN_HP` but above any go-home threshold.
#[test]
fn bots_finish_objective_fights_past_the_call() {
    let mut g = crate::testkit::sandbox();
    let pit = g.map.pit(Objective::Ember);
    let ping = Action::Ping {
        pos: pit,
        kind: PingKind::Objective,
    };
    g.issue(Seat(1), Command::Act(ping)).unwrap();
    crate::testkit::run_secs(&mut g, CALL_SECS + 5.0);
    let ember = crate::jungle::spawn_objective(&mut g, Objective::Ember);
    let take = StandingOrder::TakeObjective(Objective::Ember);
    let fighters = [Seat(1), Seat(2), Seat(3)];
    for (k, seat) in fighters.into_iter().enumerate() {
        let at = g
            .map
            .grid
            .nearest_walkable(pit + Vec2::new(-400.0 - 60.0 * k as f32, 0.0));
        crate::testkit::place(&mut g, seat, at);
        g.issue(seat, Command::Order(take.clone())).unwrap();
    }
    let hurt = JOIN_HP - 0.05;
    assert!(hurt > HOME_HP.1);
    let u = g.unit_mut(g.champion_id(Seat(2))).unwrap();
    u.hp = hurt * u.stats.max_hp;
    let mut seats = BotSeats::new(&g, 1);
    for _ in 0..TICKS_PER_SEC {
        seats.decide(&mut g);
        g.tick();
        assert!(g.unit(ember).is_some_and(|u| u.alive));
        for seat in fighters {
            let order = &g.champion_state(seat).order;
            assert_eq!(*order, take, "{seat:?} at tick {}", g.tick);
        }
    }
}

/// Bots issue `TakeObjective` only while its objective is alive: Blue gathers at
/// the Titan pit and calls Titan before it spawns, after it spawns, and after it
/// dies. (The recorded match, which takes Titan, gets no such order refused either.)
#[test]
fn bots_take_an_objective_only_while_it_is_alive() {
    let taking = |o: &StandingOrder| matches!(o, StandingOrder::TakeObjective(_));
    let refused_take =
        |r: &(Tick, Seat, Command, Reject)| matches!(&r.2, Command::Order(o) if taking(o));
    assert!(!recording().rejects.iter().any(refused_take));

    let mut g = crate::testkit::sandbox();
    let pit = g.map.pit(Objective::Titan);
    let blue: Vec<Seat> = Seat::ALL
        .into_iter()
        .filter(|s| s.team() == Team::Blue)
        .collect();
    for (k, &seat) in blue.iter().enumerate() {
        let at = g
            .map
            .grid
            .nearest_walkable(pit + Vec2::new(-500.0, -300.0 + 150.0 * k as f32));
        crate::testkit::place(&mut g, seat, at);
    }
    let call = |g: &mut Game| {
        let ping = Action::Ping {
            pos: pit,
            kind: PingKind::Objective,
        };
        g.issue(Seat::of(Team::Blue, Role::Jungle), Command::Act(ping))
            .unwrap();
    };
    let mut seats = BotSeats::new(&g, 1);
    // Runs the bots for `ticks` ticks; whether any Blue champion took the order.
    let mut play = |g: &mut Game, ticks: u32| {
        let mut took = false;
        for _ in 0..ticks {
            seats.decide(g);
            took |= blue.iter().any(|&s| taking(&g.champion_state(s).order));
            g.tick();
        }
        assert!(
            !seats.rejects.iter().any(refused_take),
            "{:?}",
            seats.rejects
        );
        took
    };
    call(&mut g);
    assert!(!play(&mut g, secs(3.0)), "Titan has not spawned");
    let titan = crate::jungle::spawn_objective(&mut g, Objective::Titan);
    call(&mut g);
    assert!(play(&mut g, secs(3.0)), "Titan is up");
    g.apply_damage(titan, 1e6, crate::stats::DamageType::True, None);
    g.tick();
    call(&mut g);
    assert!(!play(&mut g, secs(3.0)), "Titan is dead");
}

/// Titan is up and each team's jungler is level 1, far below the level it calls
/// Titan at: it calls anyway while its team leads on the public score, and not on
/// a tie.
#[test]
fn jungler_ahead_on_score_calls_titan_early() {
    let cases = [(1, 0, true), (0, 1, true), (0, 0, false)];
    for (team, (kills, structures, calls)) in
        Team::ALL.into_iter().flat_map(|t| cases.map(|c| (t, c)))
    {
        let jungler = Seat::of(team, Role::Jungle);
        let mut g = crate::testkit::sandbox();
        crate::jungle::spawn_objective(&mut g, Objective::Titan);
        let ahead = &mut g.teams[team.index()];
        (ahead.kills, ahead.structures_destroyed) = (kills, structures);
        assert_eq!(g.champion_state(jungler).level, 1);
        let mut seats = BotSeats::new(&g, 1);
        for _ in 0..secs(jungler::CALL_DELAY_SECS + 1.0) {
            seats.decide(&mut g);
            g.tick();
        }
        let pit = g.map.pit(Objective::Titan);
        let called = g.pings.iter().any(|p| {
            p.seat == jungler
                && p.kind == PingKind::Objective
                && p.pos.distance(pit) <= CALL_PIT_RADIUS
        });
        assert_eq!(
            called, calls,
            "{team:?} kills {kills}, structures {structures}"
        );
    }
}

/// While Blue holds the Titan blessing its laners, jungler, and support (whose bot
/// laner is still in the fountain) push mid lane; Red, without it, keeps to its own
/// lanes and its support farms bot.
#[test]
fn blessed_team_pushes_mid_together() {
    let mut g = crate::testkit::sandbox();
    let expires_at = g.tick + secs(g.balance().jungle.titan_blessing_secs);
    for seat in Seat::ALL.into_iter().filter(|s| s.team() == Team::Blue) {
        let id = g.champion_id(seat);
        g.unit_mut(id).unwrap().statuses.push(crate::unit::Status {
            kind: StatusKind::TitanBlessing(crate::stats::StatMods::default()),
            expires_at,
            source: None,
        });
    }
    let mut seats = BotSeats::new(&g, 1);
    seats.decide(&mut g);
    for seat in Seat::ALL {
        let order = &g.champion_state(seat).order;
        let blessed = seat.team() == Team::Blue;
        match (seat.role(), laner::lane(seat.role())) {
            (Role::Support, _) if !blessed => {
                assert_eq!(*order, StandingOrder::Farm(Lane::Bot), "{seat:?}");
            }
            _ if blessed => {
                assert_eq!(*order, StandingOrder::Push(Lane::Mid), "{seat:?}");
            }
            (_, Some(lane)) => assert_eq!(*order, StandingOrder::Push(lane), "{seat:?}"),
            (_, None) => assert!(
                !matches!(order, StandingOrder::Push(_)),
                "{seat:?}: {order:?}"
            ),
        }
    }
}

/// Titan is called, but only Blue's mid at the pit and its support can join: the
/// others are too hurt. Four are needed, so mid does not wait at the pit.
#[test]
fn bots_skip_a_gather_that_cannot_complete() {
    let mut g = crate::testkit::sandbox();
    crate::jungle::spawn_objective(&mut g, Objective::Titan);
    let pit = g.map.pit(Objective::Titan);
    let ping = Action::Ping {
        pos: pit,
        kind: PingKind::Objective,
    };
    g.issue(Seat(1), Command::Act(ping)).unwrap();
    let mid = Seat::of(Team::Blue, Role::Mid);
    let at = g.map.grid.nearest_walkable(pit + Vec2::new(-600.0, 0.0));
    crate::testkit::place(&mut g, mid, at);
    for role in [Role::Top, Role::Jungle, Role::Bot] {
        let u = g
            .unit_mut(g.champion_id(Seat::of(Team::Blue, role)))
            .unwrap();
        u.hp = (JOIN_HP - 0.2) * u.stats.max_hp;
    }
    let mut seats = BotSeats::new(&g, 1);
    seats.decide(&mut g);
    let order = &g.champion_state(mid).order;
    assert!(
        !matches!(order, StandingOrder::Hold | StandingOrder::MoveTo(_)),
        "{order:?}"
    );
}

/// Blue's jungler calls Titan; `secs_left` before the call lapses, Blue's mid, top,
/// and jungler stand at the pit and its bot laner, healthy, in the fountain (its
/// support is too hurt to join). Returns the order mid's bot gives.
fn gather_order(secs_left: f32) -> StandingOrder {
    let mut g = crate::testkit::sandbox();
    crate::jungle::spawn_objective(&mut g, Objective::Titan);
    let pit = g.map.pit(Objective::Titan);
    let ping = Action::Ping {
        pos: pit,
        kind: PingKind::Objective,
    };
    g.issue(Seat::of(Team::Blue, Role::Jungle), Command::Act(ping))
        .unwrap();
    g.advance(secs(CALL_SECS - secs_left));
    for (k, role) in [Role::Mid, Role::Top, Role::Jungle].into_iter().enumerate() {
        let at = pit + Vec2::new(-600.0, -150.0 + 150.0 * k as f32);
        let at = g.map.grid.nearest_walkable(at);
        crate::testkit::place(&mut g, Seat::of(Team::Blue, role), at);
    }
    let support = g.champion_id(Seat::of(Team::Blue, Role::Support));
    let u = g.unit_mut(support).unwrap();
    u.hp = (JOIN_HP - 0.2) * u.stats.max_hp;
    let mid = Seat::of(Team::Blue, Role::Mid);
    let mut seats = BotSeats::new(&g, 1);
    seats.decide(&mut g);
    g.champion_state(mid).order.clone()
}

/// Four are needed for Titan. With the call young, the bot laner in the fountain
/// can walk to the pit in time, so mid waits there; with 5 s left it cannot, so mid
/// does not wait for it.
#[test]
fn bots_count_only_allies_who_can_reach_the_pit_before_the_call_lapses() {
    assert_eq!(gather_order(CALL_SECS - 1.0), StandingOrder::Hold);
    let late = gather_order(5.0);
    assert!(
        !matches!(late, StandingOrder::Hold | StandingOrder::MoveTo(_)),
        "{late:?}"
    );
}

/// One bot deciding for `seat` and its commands issued, as `BotSeats` does.
fn decide_as(bot: &mut ScriptedBot, g: &mut Game, seat: Seat) {
    let obs = g.observe(seat, 0);
    let map = Arc::clone(&g.map);
    for cmd in bot.decide(&obs, &map) {
        let _ = g.issue_observed(seat, cmd);
    }
}

/// A hurt bot recalls; the recall is cut short by damage, then a second one
/// completes. Only the completed recall draws new go-home thresholds.
#[test]
fn bot_draws_new_thresholds_when_a_recall_completes() {
    let mut g = crate::testkit::sandbox();
    let seat = Seat::of(Team::Blue, Role::Top);
    crate::testkit::place(&mut g, seat, crate::testkit::open_point(0));
    let id = g.champion_id(seat);
    let u = g.unit_mut(id).unwrap();
    u.hp = (HOME_HP.0 - 0.1) * u.stats.max_hp;
    let mut bot = ScriptedBot::with_balance(seat, g.config.seed, Arc::clone(&g.config.balance));
    let drawn = |bot: &ScriptedBot| (bot.home_hp, bot.rich_extra);
    let first = drawn(&bot);
    let recalling = |g: &Game| g.champion_state(seat).recall_done_at.is_some();
    decide_as(&mut bot, &mut g, seat);
    assert!(recalling(&g));
    assert_eq!(drawn(&bot), first, "issued, not completed");
    g.apply_damage(id, 1.0, crate::stats::DamageType::True, None);
    g.tick();
    assert!(!recalling(&g));
    for _ in 0..secs(1.0) {
        decide_as(&mut bot, &mut g, seat);
        g.tick();
    }
    assert_eq!(drawn(&bot), first, "cut short");
    assert!(recalling(&g), "recalling again");
    while recalling(&g) {
        g.tick();
    }
    decide_as(&mut bot, &mut g, seat);
    assert_ne!(drawn(&bot), first, "completed");
}

#[test]
fn bot_match_is_deterministic_and_ends_at_the_cap() {
    let config = || GameConfig {
        seed: 7,
        max_game_secs: 120,
        ..GameConfig::default()
    };
    let a = run_bot_match(config(), EVERY);
    let b = run_bot_match(config(), EVERY);
    let outcome = a.outcome.unwrap();
    assert_eq!(outcome.reason, crate::game::EndReason::TimeCap);
    assert_eq!(a.tick, secs(120.0));
    assert_eq!(a.state_hash(), b.state_hash());
    assert_eq!(a.events, b.events);
}

/// Bots for Blue's seats only: Red's champions keep their starting `Hold` and stay
/// in their fountain for a minute of game time, while Blue's bots play.
#[test]
fn bot_seats_leave_other_seats_alone() {
    let mut g = Game::new(GameConfig::default());
    let (blue, red) = Seat::ALL.split_at(5);
    let start = red.iter().map(|&s| g.champion(s).pos).collect::<Vec<_>>();
    let mut seats = BotSeats::for_seats(&g, EVERY, blue);
    for _ in 0..secs(60.0) {
        seats.decide(&mut g);
        g.tick();
        for (&seat, &pos) in red.iter().zip(&start) {
            let order = &g.champion_state(seat).order;
            assert_eq!(*order, StandingOrder::Hold, "{seat:?} at tick {}", g.tick);
            assert_eq!(g.champion(seat).pos, pos, "{seat:?} at tick {}", g.tick);
        }
    }
    let issued = seats.issued;
    assert!(blue.iter().all(|s| issued[s.0 as usize] > 0), "{issued:?}");
    assert!(red.iter().all(|s| issued[s.0 as usize] == 0), "{issued:?}");
}

/// `decide` returns every command the due bots issued on its tick, in issue order,
/// each with the result `issue_observed` gave it: as many per seat as `issued`
/// counts, and its refused ones exactly those added to `rejects`. The bots believe
/// every item costs 1 gold, so the game refuses some of their purchases.
#[test]
fn decide_returns_issued_commands() {
    let mut cheap = Balance::default();
    for item in &mut cheap.items {
        item.cost = 1.0;
    }
    let believed = Game::new(GameConfig {
        balance: Arc::new(cheap),
        ..GameConfig::default()
    });
    let mut g = Game::new(GameConfig::default());
    let mut seats = BotSeats::for_seats(&believed, EVERY, &Seat::ALL);
    let (mut accepted, mut refused) = (0, 0);
    for _ in 0..secs(30.0) {
        let (issued, rejected) = (seats.issued, seats.rejects.len());
        let now = g.tick;
        let out = seats.decide(&mut g);
        for seat in Seat::ALL {
            let i = seat.0 as usize;
            let n = out.iter().filter(|(s, ..)| *s == seat).count();
            assert_eq!(
                n as u32,
                seats.issued[i] - issued[i],
                "{seat:?} at tick {now}"
            );
        }
        let errs: Vec<_> = (out.iter())
            .filter_map(|(s, c, r)| r.err().map(|e| (now, *s, c.clone(), e)))
            .collect();
        assert_eq!(errs, seats.rejects[rejected..], "tick {now}");
        refused += errs.len();
        accepted += out.len() - errs.len();
        g.tick();
    }
    assert!(
        accepted > 0 && refused > 0,
        "{accepted} accepted, {refused} refused"
    );
}

#[test]
fn on_tick_sees_every_tick() {
    let config = GameConfig {
        seed: 1,
        max_game_secs: 5,
        ..GameConfig::default()
    };
    let mut ticks = Vec::new();
    let g = run_bot_match_with(config, EVERY, &mut |g| ticks.push(g.tick));
    assert_eq!(g.tick, secs(5.0));
    assert_eq!(ticks, (1..=g.tick).collect::<Vec<_>>());
}

#[test]
fn mirror_seats_decide_on_the_same_tick() {
    for every in [1, 3, 10, 40] {
        for tick in 0..2 * every {
            for seat in &Seat::ALL[..5] {
                let mirror = Seat(seat.0 + 5);
                assert_eq!(due(*seat, tick, every), due(mirror, tick, every));
            }
        }
        // Every seat decides once per period.
        for seat in Seat::ALL {
            assert_eq!((0..every).filter(|&t| due(seat, t, every)).count(), 1);
        }
    }
}

/// The largest period still spreads the roles evenly over it, though role index
/// times period overflows 32 bits: `u32::MAX` is 5 * 858_993_459, so role k decides
/// at k * 858_993_459, and only role 0 on tick 0.
#[test]
fn due_spreads_roles_over_the_largest_period() {
    for seat in Seat::ALL {
        let offset = seat.role().index() as u32 * 858_993_459;
        assert!(due(seat, offset, u32::MAX), "{seat:?}");
        assert_eq!(due(seat, 0, u32::MAX), offset == 0, "{seat:?}");
    }
}

/// Most bush centres sit on a cell corner or edge, so several cells are nearest
/// them; each seat must pick the mirror image of its counterpart's spot, or one
/// support walks farther to ward than the other in every game.
#[test]
fn mirror_seats_ward_mirrored_spots() {
    let map = MapData::standard();
    for role in Role::ALL {
        let spots = |team: Team, mirrored: bool| {
            let mut pts: Vec<(f32, f32)> = ward_spots(&map, Seat::of(team, role))
                .into_iter()
                .map(|(_, p)| if mirrored { crate::map::mirror(p) } else { p })
                .map(|p| (p.x, p.y))
                .collect();
            pts.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
            pts
        };
        assert_eq!(spots(Team::Blue, true), spots(Team::Red, false), "{role:?}");
    }
}

/// Where `seat`'s bot, alone at `p` early in a sandbox game, places a ward or walks
/// to place one.
fn ward_choice(seat: Seat, p: Vec2) -> Option<Vec2> {
    let mut g = crate::testkit::sandbox();
    crate::testkit::place(&mut g, seat, p);
    let map = Arc::clone(&g.map);
    let cmds = ScriptedBot::new(seat, 0).decide(&g.observe(seat, 0), &map);
    cmds.into_iter().find_map(|c| match c {
        Command::Act(Action::PlaceWard { pos, .. }) => Some(pos),
        Command::Order(StandingOrder::MoveTo(pos)) => Some(pos),
        _ => None,
    })
}

/// Halfway between two of a seat's ward spots both lie in reach (or both within a
/// ward trip), equally far: the mirror seat at the mirror point must choose the
/// mirror-image spot, or one side's support and laners ward differently.
#[test]
fn mirror_seats_choose_mirrored_ward_spots() {
    let map = MapData::standard();
    let mirror = crate::map::mirror;
    let mut tied = 0;
    for role in [Role::Top, Role::Mid, Role::Bot, Role::Support] {
        let (blue, red) = (Seat::of(Team::Blue, role), Seat::of(Team::Red, role));
        let spots = ward_spots(&map, blue);
        for (i, &(_, a)) in spots.iter().enumerate() {
            for &(_, b) in &spots[i + 1..] {
                let p = (a + b) * 0.5;
                if a.distance(b) > 2.0 * support::WARD_TRIP_RADIUS || !map.grid.is_walkable(p) {
                    continue;
                }
                let Some(chosen) = ward_choice(blue, p) else {
                    continue;
                };
                let mirrored = ward_choice(red, mirror(p)).map(mirror);
                assert_eq!(mirrored, Some(chosen), "{role:?} at {p:?}");
                tied += usize::from(chosen == a || chosen == b);
            }
        }
    }
    assert!(tied >= 2, "{tied} tied choices");
}

/// A jungler clearing a camp from halfway between two of its monsters casts its
/// enemy-targeted abilities on the same one in every game (observed ids are keyed
/// by the seed and differ by team), and the mirror jungler on the mirror-image one.
#[test]
fn jungler_breaks_ties_between_camp_monsters_alike_for_both_teams() {
    let mut b = Balance::default();
    b.jungle.camp_first_spawn_secs = 0.0;
    let b = Arc::new(b);
    let map = MapData::standard();
    let mirror = crate::map::mirror;
    // A Blue camp with two monsters whose midpoint is open ground.
    let (camp, mid) = (map.camps.iter().filter(|c| c.side == Team::Blue))
        .find_map(|c| {
            let [a, b, ..] = c.monster_offsets[..] else {
                return None;
            };
            let mid = c.pos + (a + b) * 0.5;
            map.grid.is_walkable(mid).then_some((c.id, mid))
        })
        .expect("a camp with two monsters");
    let chosen = |team: Team, seed: u64| {
        let mut g = Game::new(GameConfig {
            balance: Arc::clone(&b),
            ..GameConfig::sandbox(seed)
        });
        let side = |p: Vec2| match team {
            Team::Blue => p,
            Team::Red => mirror(p),
        };
        let camp = (g.map.camps.iter())
            .find(|c| c.side == team && c.pos == side(map.camps[usize::from(camp.0)].pos))
            .unwrap()
            .id;
        crate::jungle::spawn_camp(&mut g, camp);
        let jungler = Seat::of(team, Role::Jungle);
        crate::testkit::place(&mut g, jungler, side(mid));
        crate::testkit::learn_all(&mut g, jungler);
        g.issue(jungler, Command::Order(StandingOrder::ClearCamp(camp)))
            .unwrap();
        let obs = g.observe(jungler, 0);
        let mut bot = ScriptedBot::with_balance(jungler, seed, Arc::clone(&b));
        let target = bot.decide(&obs, &map).into_iter().find_map(|c| match c {
            Command::Act(Action::Cast {
                target: crate::orders::CastTarget::Unit(id),
                ..
            }) => Some(id),
            _ => None,
        });
        let target = target.expect("casts on a monster");
        side(obs.units.iter().find(|u| u.id == target).unwrap().pos)
    };
    let first = chosen(Team::Blue, 0);
    for seed in 0..8 {
        for team in Team::ALL {
            assert_eq!(chosen(team, seed), first, "{team:?} seed {seed}");
        }
    }
}

/// A support walking back to its bot laner passes within ward-trip range of its
/// river bush, which lies behind a wall: the way there first leads away from it.
/// It must not start the trip, give it up, and start it again every decision; it
/// reaches its bot laner.
#[test]
fn support_does_not_stall_at_a_bush_behind_a_wall() {
    for team in Team::ALL {
        let mut g = crate::testkit::sandbox();
        let at = |p: Vec2| match team {
            Team::Blue => p,
            Team::Red => crate::map::mirror(p),
        };
        let (support, carry) = (Seat::of(team, Role::Support), Seat::of(team, Role::Bot));
        crate::testkit::place(&mut g, carry, at(Vec2::new(10400.0, 1050.0)));
        crate::testkit::place(&mut g, support, at(Vec2::new(7250.0, 1050.0)));
        let mut bot = ScriptedBot::new(support, 0);
        let map = Arc::clone(&g.map);
        for _ in 0..secs(20.0) {
            if g.tick.is_multiple_of(EVERY) {
                for cmd in bot.decide(&g.observe(support, 0), &map) {
                    g.issue_observed(support, cmd).unwrap();
                }
            }
            g.tick();
        }
        let gap = g.champion(support).pos.distance(g.champion(carry).pos);
        assert!(gap < 1200.0, "{team:?}: {gap} from its bot laner");
    }
}

/// Wall-clock benchmark, kept out of CI. Run locally with
/// `cargo test --release -p moba-core bench_bot_match -- --ignored --nocapture`.
#[test]
#[ignore]
fn bench_bot_match() {
    let start = std::time::Instant::now();
    let g = run_bot_match(GameConfig::default(), EVERY);
    let wall = start.elapsed().as_secs_f64();
    let outcome = g.outcome.unwrap();
    println!(
        "one bot match: {wall:.2} s wall clock for {:.0} s of game ({:.1} us per tick)",
        g.game_secs(),
        wall * 1e6 / f64::from(g.tick)
    );
    println!(
        "{:?} by {:?}; kills {} / {}; structures destroyed {} / {}",
        outcome.winner,
        outcome.reason,
        g.teams[0].kills,
        g.teams[1].kills,
        g.teams[0].structures_destroyed,
        g.teams[1].structures_destroyed
    );
    for o in [Objective::Ember, Objective::Titan] {
        let taken = |team| {
            g.events
                .iter()
                .filter(|(_, e)| {
                    matches!(e, crate::events::Event::ObjectiveKilled { objective, team: t, .. }
                    if *objective == o && *t == team)
                })
                .count()
        };
        println!("{o:?} taken {} / {}", taken(Team::Blue), taken(Team::Red));
    }
}
