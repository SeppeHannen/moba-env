"""`MobaEnv`: reset, step, rewards, infos, and the argument rulings."""

from typing import Any

import pytest

from moba_env import Engine, MobaEnv

HOLD = {"type": "hold"}
BOTS = range(1, 10)


def run_to_end(env: MobaEnv, ticks: int = 400) -> list[Any]:
    """Steps with no commands until the game ends; returns every step's result."""
    results = []
    while env.engine.outcome is None:
        results.append(env.step({}, ticks=ticks))
    return results


def test_reset_returns_agent_observations() -> None:
    env = MobaEnv()
    observations = env.reset(1)
    assert env.agents == list(range(10))
    assert list(observations) == env.agents
    for seat, observation in observations.items():
        assert observation["seat"] == seat
        assert observation["tick"] == 0


def test_bots_fill_other_seats() -> None:
    env = MobaEnv(bot_seats=BOTS)
    assert env.agents == [0]
    assert list(env.reset(1)) == [0]
    obs, rewards, terminations, truncations, infos = env.step({}, ticks=5)
    for result in (obs, rewards, terminations, truncations, infos):
        assert list(result) == [0]


def test_engine_before_reset_raises() -> None:
    env = MobaEnv()
    with pytest.raises(RuntimeError):
        _ = env.engine
    with pytest.raises(RuntimeError):
        env.step({})


def test_reset_twice_starts_fresh() -> None:
    env = MobaEnv(bot_seats=BOTS)
    env.reset(1)
    env.step({0: [{"type": "buy", "item": "iron_blade"}]}, ticks=40)
    first = env.engine
    env.reset(1)
    assert env.engine is not first
    assert env.engine.tick == 0
    assert env.engine.state_hash() == Engine(1, bot_seats=BOTS).state_hash()
    *_, infos = env.step({}, ticks=1)
    assert infos[0]["events"] == env.engine.events()


def test_step_rewards_at_end_only() -> None:
    env = MobaEnv(max_game_secs=600, bot_seats=BOTS)
    env.reset(3)
    results = run_to_end(env)
    assert len(results) > 1
    for _, rewards, terminations, truncations, _ in results[:-1]:
        assert rewards == {0: 0.0}
        assert terminations == {0: False}
        assert truncations == {0: False}
    _, rewards, terminations, truncations, _ = results[-1]
    outcome = env.engine.outcome
    assert outcome is not None
    expected = 0.0 if outcome["winner"] is None else 1.0 if outcome["winner"] == "blue" else -1.0
    assert rewards == {0: expected}
    assert terminations == {0: True}
    assert truncations == {0: False}


def test_draw_rewards_zero_for_every_agent() -> None:
    env = MobaEnv(max_game_secs=30)
    env.reset(1)
    results = run_to_end(env)
    outcome = env.engine.outcome
    assert outcome is not None
    assert outcome["winner"] is None
    _, rewards, terminations, _, _ = results[-1]
    assert rewards == dict.fromkeys(range(10), 0.0)
    assert terminations == dict.fromkeys(range(10), True)


def test_win_and_loss_rewards_by_team() -> None:
    env = MobaEnv(max_game_secs=600, bot_seats=[1, 2, 3, 4, 6, 7, 8, 9])
    env.reset(3)
    results = run_to_end(env, ticks=1000)
    outcome = env.engine.outcome
    assert outcome is not None
    assert outcome["winner"] is not None
    _, rewards, _, _, _ = results[-1]
    blue_won = outcome["winner"] == "blue"
    assert rewards == {0: 1.0 if blue_won else -1.0, 5: -1.0 if blue_won else 1.0}


def test_step_after_end_raises() -> None:
    env = MobaEnv(max_game_secs=30, bot_seats=BOTS)
    env.reset(1)
    run_to_end(env)
    with pytest.raises(RuntimeError):
        env.step({})


def test_rejects_reported_in_info() -> None:
    env = MobaEnv(bot_seats=BOTS)
    env.reset(1)
    commands = [HOLD, {"type": "buy", "item": "iron_blade"}, {"type": "use_potion"}]
    *_, infos = env.step({0: commands})
    rejects = infos[0]["rejects"]
    assert rejects
    for index, reason in rejects:
        assert 0 <= index < len(commands)
        assert isinstance(reason, str)
    assert [i for i, _ in rejects] == sorted(i for i, _ in rejects)
    assert env.engine.seat_stats()[0]["commands_rejected"] == len(rejects)


def test_info_has_team_components() -> None:
    env = MobaEnv(bot_seats=BOTS)
    env.reset(1)
    *_, infos = env.step({}, ticks=20)
    blue, red = env.engine.team_stats()
    assert infos[0]["team"] == blue
    assert infos[0]["enemy"] == red
    assert set(blue) >= {
        "gold_earned",
        "xp",
        "kills",
        "structures_destroyed",
        "ember_stacks",
        "titans",
    }
    env2 = MobaEnv(bot_seats=[0, 1, 2, 3, 4, 5, 6, 7, 8])
    env2.reset(1)
    *_, infos2 = env2.step({}, ticks=20)
    assert infos2[9]["team"] == env2.engine.team_stats()[1]
    assert infos2[9]["enemy"] == env2.engine.team_stats()[0]


def test_events_are_this_steps_only() -> None:
    env = MobaEnv(max_game_secs=600, bot_seats=BOTS)
    env.reset(3)
    collected: list[Any] = []
    for _, _, _, _, infos in run_to_end(env):
        collected.extend(infos[0]["events"])
    assert collected == env.engine.events()
    assert collected[-1]["event"]["type"] == "game_over"


def test_command_for_bot_seat_raises() -> None:
    env = MobaEnv(bot_seats=BOTS)
    env.reset(1)
    with pytest.raises(ValueError):
        env.step({1: [HOLD]})


def test_non_agent_seat_issues_nothing() -> None:
    env = MobaEnv(bot_seats=BOTS)
    env.reset(1)
    with pytest.raises(ValueError):
        env.step({0: [{"type": "buy", "item": "iron_blade"}], 1: [HOLD], 42: [HOLD]})
    assert env.engine.seat_stats()[0]["commands_issued"] == 0
    assert env.engine.tick == 0


def test_ticks_below_one_raises() -> None:
    env = MobaEnv(bot_seats=BOTS)
    env.reset(1)
    with pytest.raises(ValueError):
        env.step({}, ticks=0)
    assert env.engine.tick == 0


def test_does_not_drain_command_log() -> None:
    env = MobaEnv(bot_seats=BOTS)
    env.reset(1)
    env.step({0: [HOLD]})
    log = env.engine.drain_command_log()
    assert any(entry["seat"] == 0 and entry["source"] == "agent" for entry in log)


def test_observation_announcements_cover_the_step() -> None:
    env = MobaEnv(bot_seats=BOTS)
    env.reset(1)
    env.step({}, ticks=10)
    start = env.engine.tick
    obs, *_ = env.step({0: [{"type": "ping", "point": [10.0, 10.0], "kind": "danger"}]}, ticks=3)
    assert obs[0]["tick"] == start + 3
    assert all(p["tick"] >= start for p in obs[0]["pings"])
    assert obs[0]["pings"]


def test_same_seed_same_commands_same_hash() -> None:
    hashes = []
    for _ in range(2):
        env = MobaEnv(bot_seats=BOTS)
        env.reset(7)
        env.step({0: [{"type": "attack_move", "point": [100.0, 100.0]}]}, ticks=200)
        env.step({0: [{"type": "recall"}]}, ticks=100)
        hashes.append(env.engine.state_hash())
    assert hashes[0] == hashes[1]
