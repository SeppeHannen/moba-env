//! Plain-text descriptions of abilities and summoner spells, for prompts. Every
//! number comes from the `Balance` passed in, so the text always states the rules
//! the game is played with.

use crate::abilities::{AbilityEffect, Summoner, Targeting, rank_count};
use crate::balance::Balance;
use crate::champions::ChampionKind;
use crate::types::Slot;

/// One ability of `kind`: its name and slot, what it is aimed at and how far, its
/// cooldown (before ability haste) and mana by rank, and what it does, numbers by
/// rank. For example (numbers illustrative): "Shatter Strike (Q): no target.
/// Cooldown 8/7 s, mana 30. The next basic attack within 4 s deals 190/345 (+0.09
/// AD) bonus physical damage and slows the target by 30% for 1.5 s."
pub fn ability_text(balance: &Balance, kind: ChampionKind, slot: Slot) -> String {
    ability_description(balance, kind, slot, false)
}

/// Describe a slot under the selected control rules, including displacement.
pub fn ability_description(
    balance: &Balance,
    kind: ChampionKind,
    slot: Slot,
    player_controls: bool,
) -> String {
    let def = &balance.champion(kind).abilities[slot.index()];
    let ranks = usize::from(rank_count(slot));
    let range = num(def.range);
    let aim = match def.targeting {
        Targeting::SelfCast => "no target".to_string(),
        Targeting::EnemyUnit => format!("enemy champion, minion, or monster within {range}"),
        Targeting::EnemyChampion => format!("enemy champion within {range}"),
        Targeting::AllyChampion => format!("allied champion or self within {range}"),
        Targeting::OtherAllyChampion => format!("another allied champion within {range}"),
        Targeting::Point => format!("point within {range}"),
    };
    let does = match &def.effect {
        AbilityEffect::ShatterStrike(p) => format!(
            "The next basic attack within {} deals {} (+{} AD) bonus physical damage and \
             slows the target by {} for {}.",
            duration(p.window_secs),
            per_rank(&p.bonus),
            num(p.ad_ratio),
            percent(p.slow),
            duration(p.slow_secs),
        ),
        AbilityEffect::StoneSkin(p) => format!(
            "Shields the caster for {} (+{} max HP) and gives it {} armor, both for {}.",
            per_rank(&p.shield),
            num(p.hp_ratio),
            per_rank(&p.armor),
            duration(p.duration_secs),
        ),
        AbilityEffect::Charge(p) => format!(
            "Dashes to the point at speed {}, stopping at walls. The first enemy champion \
             it touches ends the dash, takes {} (+{} AD) physical damage, and is {} \
             for {}.",
            num(p.speed),
            per_rank(&p.damage),
            num(p.ad_ratio),
            if player_controls {
                "knocked airborne"
            } else {
                "stunned"
            },
            duration(p.stun_secs),
        ),
        AbilityEffect::Landslide(p) => format!(
            "After {}, deals {} (+{} AD) physical damage to enemies within {} of the \
             caster and stuns them for {}. It moves with the caster and is lost if the \
             caster dies first.",
            duration(p.delay_secs),
            per_rank(&p.damage),
            num(p.ad_ratio),
            num(p.radius),
            duration(p.stun_secs),
        ),
        AbilityEffect::Lunge(p) => format!(
            "Dashes after the target at speed {}, dealing {} (+{} AD) physical damage on \
             contact.",
            num(p.speed),
            per_rank(&p.damage),
            num(p.ad_ratio),
        ),
        AbilityEffect::Bramble(p) => format!(
            "Deals {} (+{} AD) physical damage to enemies within {} of the caster, who \
             heals {} for each minion hit and {} for each champion or monster hit.",
            per_rank(&p.damage),
            num(p.ad_ratio),
            num(p.radius),
            per_rank(&p.heal),
            per_rank(&p.heal_champion_or_monster),
        ),
        AbilityEffect::Hamstring(p) => format!(
            "Deals {} (+{} AD) physical damage to the target and slows it by {} for {}.",
            per_rank(&p.damage),
            num(p.ad_ratio),
            percent(p.slow),
            duration(p.slow_secs),
        ),
        AbilityEffect::Hunt(p) => format!(
            "Dashes after the target at speed {}, dealing {} (+{} AD) (+{} target's missing \
             HP) physical damage on contact.",
            num(p.speed),
            per_rank(&p.damage),
            num(p.ad_ratio),
            per_rank(&p.missing_hp_ratio),
        ),
        AbilityEffect::ArcBolt(p) => format!(
            "Fires a bolt {range} long and {} wide toward the point at speed {}; the first \
             enemy it hits takes {} (+{} AP) magic damage.",
            num(p.width),
            num(p.speed),
            per_rank(&p.damage),
            num(p.ap_ratio),
        ),
        AbilityEffect::GravityWell(p) => format!(
            "After {}, deals {} (+{} AP) magic damage to enemies within {} of the point and \
             stuns them for {}.",
            duration(p.delay_secs),
            per_rank(&p.damage),
            num(p.ap_ratio),
            num(p.radius),
            duration(p.stun_secs),
        ),
        AbilityEffect::Blink => "Teleports to the point, across walls.".to_string(),
        AbilityEffect::Starfall(p) => format!(
            "Deals {} (+{} AP) magic damage in total to enemies within {} of the point, in \
             {} equal pulses over {}, the first at once.",
            per_rank(&p.damage),
            num(p.ap_ratio),
            num(p.radius),
            num(p.pulses.max(1) as f32),
            duration(p.duration_secs),
        ),
        AbilityEffect::Volley(p) => format!(
            "Deals {} (+{} AD) physical damage to every enemy in a strip {range} long and \
             {} wide from the caster toward the point.",
            per_rank(&p.damage),
            num(p.ad_ratio),
            num(p.width),
        ),
        AbilityEffect::Focus(p) => format!(
            "Gives the caster +{} attack speed for {}.",
            percent(p.attack_speed_pct),
            duration(p.duration_secs),
        ),
        AbilityEffect::Tumble(p) => format!(
            "Dashes {range} toward the point at speed {}, stopping at walls.",
            num(p.speed),
        ),
        AbilityEffect::Longshot(p) => format!(
            "Fires an arrow {range} long and {} wide toward the point at speed {}, passing \
             through everything but enemy champions; the first enemy champion it hits takes \
             {} (+{} AD) physical damage.",
            num(p.width),
            num(p.speed),
            per_rank(&p.damage),
            num(p.ad_ratio),
        ),
        AbilityEffect::Bind(p) => format!(
            "Fires a bind {range} long and {} wide toward the point at speed {}; the first \
             enemy it hits takes {} (+{} AP) magic damage and is rooted for {}.",
            num(p.width),
            num(p.speed),
            per_rank(&p.damage),
            num(p.ap_ratio),
            duration(p.root_secs),
        ),
        AbilityEffect::Mend(p) => format!(
            "Heals the target for {} (+{} AP).",
            per_rank(&p.heal),
            num(p.ap_ratio),
        ),
        AbilityEffect::Bulwark(p) => format!(
            "Shields the target for {} (+{} AP) and gives it +{} move speed, both for {}.",
            per_rank(&p.shield),
            num(p.ap_ratio),
            percent(p.move_speed_pct),
            duration(p.duration_secs),
        ),
        AbilityEffect::Sanctuary(p) => format!(
            "Heals allied champions within {} of the point for {} (+{} AP) in total, in {} \
             equal pulses over {}, the first at once; until the next pulse they take {} less \
             damage.",
            num(p.radius),
            per_rank(&p.heal),
            num(p.ap_ratio),
            num(p.pulses.max(1) as f32),
            duration(p.duration_secs),
            percent(p.damage_reduction),
        ),
    };
    format!(
        "{} ({slot:?}): {aim}. Cooldown {} s, mana {}. {does}",
        def.name,
        per_rank(&def.cooldown[..ranks]),
        per_rank(&def.mana[..ranks]),
    )
}

/// One-line arena instructions. The HUD supplies the rank, costs and live amounts.
pub fn ability_summary(effect: &AbilityEffect) -> String {
    use AbilityEffect::*;
    match effect {
        ShatterStrike(p) => format!(
            "Empower your next attack within {} to slow by {} for {}.",
            duration(p.window_secs),
            percent(p.slow),
            duration(p.slow_secs)
        ),
        StoneSkin(p) => format!("Gain a shield and armor for {}.", duration(p.duration_secs)),
        Charge(p) => format!(
            "Dash and knock up the first enemy champion for {}.",
            duration(p.stun_secs)
        ),
        Landslide(p) => format!(
            "After {}, stun nearby enemies for {}.",
            duration(p.delay_secs),
            duration(p.stun_secs)
        ),
        Lunge(_) => "Dash to an enemy and strike on contact.".into(),
        Bramble(_) => "Strike nearby enemies and heal for each hit.".into(),
        Hamstring(p) => format!(
            "Strike an enemy and slow by {} for {}.",
            percent(p.slow),
            duration(p.slow_secs)
        ),
        Hunt(_) => "Leap to an enemy champion and strike on contact.".into(),
        ArcBolt(_) => "Fire a bolt that hits the first enemy in its path.".into(),
        GravityWell(p) => format!(
            "After {}, stun enemies in the circle for {}.",
            duration(p.delay_secs),
            duration(p.stun_secs)
        ),
        Blink => "Teleport to a point, even across walls.".into(),
        Starfall(p) => format!(
            "Strike enemies in the circle over {}. First pulse is immediate.",
            duration(p.duration_secs)
        ),
        Volley(_) => "Strike all enemies in a straight line.".into(),
        Focus(p) => format!(
            "Gain {} attack speed for {}.",
            percent(p.attack_speed_pct),
            duration(p.duration_secs)
        ),
        Tumble(_) => "Dash toward the cursor, stopping at walls.".into(),
        Longshot(_) => "Fire through minions to hit the first enemy champion.".into(),
        Bind(p) => format!("Root the first enemy hit for {}.", duration(p.root_secs)),
        Mend(_) => "Heal yourself or an allied champion.".into(),
        Bulwark(p) => format!(
            "Shield another ally and grant {} move speed for {}.",
            percent(p.move_speed_pct),
            duration(p.duration_secs)
        ),
        Sanctuary(p) => format!(
            "Heal allies in the circle over {} and reduce damage taken by {}.",
            duration(p.duration_secs),
            percent(p.damage_reduction)
        ),
    }
}

/// One summoner spell: its name, what it is aimed at and how far, its cooldown
/// (which ability haste does not shorten), what it does, and which seats have it.
pub fn summoner_text(balance: &Balance, summoner: Summoner) -> String {
    let b = &balance.summoners;
    let cooldown = duration(summoner.cooldown_secs(b));
    match summoner {
        Summoner::Flash => format!(
            "Flash: point within {}. Cooldown {cooldown}. Teleports to the point, across \
             walls. Every seat has it.",
            num(b.flash_range),
        ),
        Summoner::Smite => format!(
            "Smite: enemy minion or monster within {}. Cooldown {cooldown}. Deals {} true \
             damage, plus {} for each level after the first. Only the jungle seat has it.",
            num(b.smite_range),
            num(b.smite_damage),
            num(b.smite_damage_per_level),
        ),
        Summoner::Heal => format!(
            "Heal: no target. Cooldown {cooldown}. Heals the caster and the other allied \
             champion within {} with the lowest HP fraction by {} each, plus {} for each \
             level after the first. Every seat but the jungle has it.",
            num(b.heal_range),
            num(b.heal_amount),
            num(b.heal_per_level),
        ),
    }
}

/// `x` rounded to at most three decimals, printed without trailing zeros: `8`, `7.5`,
/// `0.225`. Every number in the text goes through here; `Balance` values have at most
/// three decimals, so each prints exactly (see `printed_numbers_match_balance`).
fn num(x: f32) -> String {
    let rounded = (x * 1000.0 + 0.5).floor() / 1000.0;
    format!("{rounded}")
}

/// Values by rank joined with `/`, or one value when every rank prints alike.
fn per_rank(values: &[f32]) -> String {
    let printed: Vec<String> = values.iter().map(|&v| num(v)).collect();
    if printed.iter().all(|p| *p == printed[0]) {
        printed[0].clone()
    } else {
        printed.join("/")
    }
}

/// A fraction the game applies as a percentage, as in `30%`.
fn percent(fraction: f32) -> String {
    format!("{}%", num(fraction * 100.0))
}

/// Seconds, as in `1.5 s`.
fn duration(secs: f32) -> String {
    format!("{} s", num(secs))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SLOTS: [Slot; 4] = [Slot::Q, Slot::W, Slot::E, Slot::R];

    /// Whether `text` gives `cooldown` as printed, first of its ranks or alone.
    fn gives_cooldown(text: &str, cooldown: f32) -> bool {
        let c = num(cooldown);
        text.contains(&format!("Cooldown {c}/")) || text.contains(&format!("Cooldown {c} s"))
    }

    #[test]
    fn every_ability_has_text() {
        let b = Balance::default();
        for kind in ChampionKind::ALL {
            for slot in SLOTS {
                let def = &b.champion(kind).abilities[slot.index()];
                let text = ability_text(&b, kind, slot);
                assert!(
                    text.starts_with(&format!("{} ({slot:?}): ", def.name)),
                    "{text}"
                );
                assert!(gives_cooldown(&text, def.cooldown[0]), "{text}");
            }
        }
        let s = &b.summoners;
        for (spell, name, cooldown) in [
            (Summoner::Flash, "Flash", s.flash_cooldown_secs),
            (Summoner::Smite, "Smite", s.smite_cooldown_secs),
            (Summoner::Heal, "Heal", s.heal_cooldown_secs),
        ] {
            let text = summoner_text(&b, spell);
            assert!(text.starts_with(&format!("{name}: ")), "{text}");
            assert!(gives_cooldown(&text, cooldown), "{text}");
        }
    }

    /// Arc Bolt's rank 3 damage changed in a copy of the default balance: its text
    /// gives the new damage, and the rest of Vesper's kit reads as before.
    #[test]
    fn ability_text_follows_balance() {
        let b = Balance::default();
        let mut changed = b.clone();
        let vesper = &mut changed.champions[ChampionKind::Vesper.index()];
        let AbilityEffect::ArcBolt(bolt) = &mut vesper.abilities[Slot::Q.index()].effect else {
            panic!("Vesper's Q is Arc Bolt");
        };
        bolt.damage[2] += 111.0;
        let damage = per_rank(&bolt.damage);
        let text = |b: &Balance, slot| ability_text(b, ChampionKind::Vesper, slot);
        assert_ne!(text(&b, Slot::Q), text(&changed, Slot::Q));
        assert!(text(&changed, Slot::Q).contains(&damage), "{damage}");
        for slot in [Slot::W, Slot::E, Slot::R] {
            assert_eq!(text(&b, slot), text(&changed, slot), "{slot:?}");
        }
    }

    /// Checked by hand against `gravel::shatter_strike` and `combat::empowerment`:
    /// the cast empowers the next basic attack (physical) for the window, adding the
    /// bonus plus the AD ratio times Gravel's attack damage, and that attack slows.
    #[test]
    fn gravel_q_text_snapshot() {
        assert_eq!(
            ability_text(&Balance::default(), ChampionKind::Gravel, Slot::Q),
            "Shatter Strike (Q): no target. Cooldown 8/7.5/7/6.5/6 s, mana 30. The next \
             basic attack within 4 s deals 190/345/505/550/595 (+0.09 AD) bonus physical \
             damage and slows the target by 30% for 1.5 s."
        );
    }

    /// The numbers in `s`: every run of digits and points that starts with a digit,
    /// less a closing point that ends a sentence.
    fn numbers(s: &str) -> Vec<f32> {
        let mut out = Vec::new();
        let mut run = String::new();
        for c in s.chars().chain([' ']) {
            if c.is_ascii_digit() || (c == '.' && !run.is_empty()) {
                run.push(c);
            } else if !run.is_empty() {
                out.push(run.trim_end_matches('.').parse().expect("a number"));
                run.clear();
            }
        }
        out
    }

    /// The numbers `text` prints that are none of the numbers of `source` (a `Debug`
    /// print of what it describes), as a value or as a percentage, within the f32
    /// rounding of the printed decimal.
    fn unmatched(text: &str, source: &str) -> Vec<f32> {
        let values = numbers(source);
        let near = |a: f32, b: f32| (a - b).abs() <= f32::EPSILON * a.abs().max(b.abs());
        let printed_exactly = |p: f32| values.iter().any(|&v| near(p, v) || near(p / 100.0, v));
        numbers(text)
            .into_iter()
            .filter(|&p| !printed_exactly(p))
            .collect()
    }

    /// Every ability and summoner text under `b` with the `Debug` print of what it
    /// describes: the ability's `AbilityDef`, or the `SummonerBalance`.
    fn texts_and_sources(b: &Balance) -> Vec<(String, String)> {
        let mut all = Vec::new();
        for kind in ChampionKind::ALL {
            for slot in SLOTS {
                let def = &b.champion(kind).abilities[slot.index()];
                all.push((ability_text(b, kind, slot), format!("{def:?}")));
            }
        }
        for spell in [Summoner::Flash, Summoner::Smite, Summoner::Heal] {
            all.push((summoner_text(b, spell), format!("{:?}", b.summoners)));
        }
        all
    }

    /// Models read the text as the rules, so every number it prints is a number of
    /// the `Balance` exactly, never rounded away from it, and it prints no number of
    /// its own. A ratio with a fourth decimal, which no printed form under three
    /// decimals can give exactly, is caught.
    #[test]
    fn printed_numbers_match_balance() {
        let lossy = |b: &Balance| -> Vec<f32> {
            (texts_and_sources(b).iter())
                .flat_map(|(text, source)| unmatched(text, source))
                .collect()
        };
        let b = Balance::default();
        assert_eq!(lossy(&b), Vec::<f32>::new());
        let mut finer = b.clone();
        let thorn = &mut finer.champions[ChampionKind::Thorn.index()];
        let AbilityEffect::Hunt(hunt) = &mut thorn.abilities[Slot::R.index()].effect else {
            panic!("Thorn's R is Hunt");
        };
        hunt.ad_ratio = 0.2255;
        let printed: f32 = num(0.2255).parse().expect("a number");
        assert_eq!(lossy(&finer), [printed]);
    }

    #[test]
    fn numbers_print_rounded_without_trailing_zeros() {
        let printed = [8.0, 7.5, 0.35, 0.3 * 100.0, 1130.0, 0.225, 2.0 / 3.0].map(num);
        assert_eq!(
            printed,
            ["8", "7.5", "0.35", "30", "1130", "0.225", "0.667"]
        );
        assert_eq!(per_rank(&[30.0; 5]), "30");
        assert_eq!(per_rank(&[8.0, 7.5, 7.0]), "8/7.5/7");
    }
}
