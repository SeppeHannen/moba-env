"""The engine binding: bot seats inside `advance`, game over, the GIL, and argument checks."""

import ast
import inspect
import itertools
import threading
import time
from collections.abc import Callable, Iterator
from importlib.metadata import version
from pathlib import Path
from typing import Any

import pytest

import moba_env
from moba_env import Engine, bot_match_hash
from moba_env._core import DEFAULT_MAX_GAME_SECS, TICKS_PER_SEC

STUB = Path(__file__).parents[1] / "moba_env" / "_core.pyi"


def test_version_is_crate_version() -> None:
    assert moba_env.__version__ == version("moba-env")


def test_new_engine_at_tick_zero() -> None:
    engine = Engine(1)
    assert engine.tick == 0
    assert engine.game_secs == 0.0
    assert engine.outcome is None


def stub_engine_default(name: str) -> object:
    """The default the stub's `Engine.__init__` gives keyword argument `name`."""
    tree = ast.parse(STUB.read_text())
    engine = next(n for n in tree.body if isinstance(n, ast.ClassDef) and n.name == "Engine")
    init = next(n for n in engine.body if isinstance(n, ast.FunctionDef) and n.name == "__init__")
    names = [a.arg for a in init.args.kwonlyargs]
    default = init.args.kw_defaults[names.index(name)]
    assert default is not None
    return ast.literal_eval(default)


def test_max_game_secs_default_is_the_core_default() -> None:
    """The signature and the stub spell the default as a literal; it must be GameConfig's."""
    signature = inspect.signature(Engine).parameters["max_game_secs"].default
    assert signature == stub_engine_default("max_game_secs") == DEFAULT_MAX_GAME_SECS


def test_ticks_per_sec_is_the_catalog_rate() -> None:
    assert TICKS_PER_SEC == Engine(1).catalog()["ticks_per_sec"] == 20


def test_game_secs_is_exact() -> None:
    engine = Engine(1)
    engine.advance(1)
    assert engine.game_secs == 0.05
    engine.advance(19)
    assert engine.game_secs == 1.0


def test_all_bot_engine_matches_rust_match() -> None:
    engine = Engine(1, bot_seats=range(10))
    while engine.outcome is None:
        engine.advance(1000)
    assert engine.state_hash() == bot_match_hash(1)


def test_advance_stops_at_game_over() -> None:
    engine = Engine(1, max_game_secs=60, bot_seats=range(10))
    assert engine.advance(10_000) == 60 * 20
    assert engine.tick == 60 * 20
    assert engine.game_secs == 60.0
    outcome = engine.outcome
    assert outcome is not None
    assert outcome["reason"] == "time_cap"
    assert outcome["tick"] == 60 * 20
    assert outcome["winner"] in ("blue", "red", None)
    assert engine.advance(100) == 0
    assert engine.tick == 60 * 20


def test_bot_seats_act_inside_advance() -> None:
    idle, one_bot = Engine(1), Engine(1, bot_seats=[0])
    assert idle.advance(200) == one_bot.advance(200) == 200
    assert idle.state_hash() != one_bot.state_hash()


@pytest.mark.parametrize("every", [2**30 + 1, 2**31 + 1, 2**32 - 1])
def test_huge_decide_interval_keeps_the_role_spread(every: int) -> None:
    """Role k of 5 decides k/5 of the way through the interval, so on tick 0 only the
    top laners do, even where k times the interval overflows 32 bits (wrapped, the
    support's offset for 2**30 + 1 and the mid's for 2**31 + 1 came out 0)."""
    tops = Engine(1, bot_seats=[0, 5])
    everyone = Engine(1, bot_seats=range(10), bot_decide_every_ticks=every)
    assert tops.advance(1) == everyone.advance(1) == 1
    assert everyone.state_hash() == tops.state_hash()


def test_bot_seats_takes_any_iterable() -> None:
    hashes = set()
    for seats in ([2, 7], (7, 2), {2, 7}, (s for s in [2, 7])):
        engine = Engine(1, bot_seats=seats)
        engine.advance(200)
        hashes.add(engine.state_hash())
    assert len(hashes) == 1


def counted_while(run: Callable[[], object]) -> int:
    """How many times another thread went round a loop while `run` ran.

    The thread starts counting just before `run` is called, and each round yields the GIL
    with `time.sleep(0)`. If `run` held the GIL throughout, the thread could only count
    the few rounds it gets as the call begins and ends.
    """
    started, stop = threading.Event(), threading.Event()
    rounds = 0

    def count() -> None:
        nonlocal rounds
        started.wait()
        while not stop.is_set():
            rounds += 1
            time.sleep(0)

    thread = threading.Thread(target=count)
    thread.start()
    started.set()
    try:
        run()
    finally:
        stop.set()
        thread.join()
    return rounds


def test_bot_match_hash_releases_the_gil() -> None:
    assert counted_while(lambda: bot_match_hash(1)) > 1000


def test_advance_releases_the_gil() -> None:
    engine = Engine(1, bot_seats=range(10))
    assert counted_while(lambda: engine.advance(600 * 20)) > 1000


@pytest.mark.parametrize("seats", [[10], [-1], [0, 2**64], [2**80], [-(2**80)]])
def test_bad_bot_seat_raises(seats: list[int]) -> None:
    with pytest.raises(ValueError, match="bot_seats"):
        Engine(1, bot_seats=seats)


def test_duplicate_bot_seat_raises() -> None:
    with pytest.raises(ValueError, match="bot_seats"):
        Engine(1, bot_seats=[3, 4, 3])


def test_bot_seats_checked_while_iterating() -> None:
    """The bad seat raises before the iterable is drawn on further."""
    drawn = 0

    def seats() -> Iterator[int]:
        nonlocal drawn
        for seat in range(100):
            drawn += 1
            yield seat

    with pytest.raises(ValueError, match="bot_seats"):
        Engine(1, bot_seats=seats())
    assert drawn == 11


def test_bot_seat_of_wrong_type_names_bot_seats() -> None:
    with pytest.raises(TypeError, match="bot_seats"):
        Engine(1, bot_seats=[0, "1"])


@pytest.mark.parametrize("seats", [itertools.count(), itertools.repeat(3)])
def test_endless_bot_seats_raise(seats: Iterator[int]) -> None:
    with pytest.raises(ValueError, match="bot_seats"):
        Engine(1, bot_seats=seats)


@pytest.mark.parametrize(
    ("kwargs", "name"),
    [
        ({"seed": -1}, "seed"),
        ({"seed": 2**64}, "seed"),
        ({"seed": 1, "max_game_secs": 0}, "max_game_secs"),
        ({"seed": 1, "max_game_secs": 2**32}, "max_game_secs"),
        ({"seed": 1, "bot_decide_every_ticks": 0}, "bot_decide_every_ticks"),
        ({"seed": 1, "bot_decide_every_ticks": -5}, "bot_decide_every_ticks"),
        ({"seed": 1, "bot_decide_every_ticks": 2**32}, "bot_decide_every_ticks"),
    ],
)
def test_out_of_range_engine_argument_raises(kwargs: dict[str, Any], name: str) -> None:
    with pytest.raises(ValueError, match=name):
        Engine(**kwargs)


@pytest.mark.parametrize("ticks", [-1, 2**64])
def test_out_of_range_advance_raises(ticks: int) -> None:
    engine = Engine(1)
    with pytest.raises(ValueError, match="ticks"):
        engine.advance(ticks)
    assert engine.tick == 0


@pytest.mark.parametrize(
    ("kwargs", "name"),
    [
        ({"seed": -1}, "seed"),
        ({"seed": 2**64}, "seed"),
        ({"seed": 1, "decide_every_ticks": 0}, "decide_every_ticks"),
        ({"seed": 1, "decide_every_ticks": -1}, "decide_every_ticks"),
        ({"seed": 1, "decide_every_ticks": 2**32}, "decide_every_ticks"),
    ],
)
def test_out_of_range_bot_match_hash_argument_raises(kwargs: dict[str, int], name: str) -> None:
    with pytest.raises(ValueError, match=name):
        bot_match_hash(**kwargs)


@pytest.mark.parametrize(
    "make",
    [
        pytest.param(lambda: Engine("1"), id="seed-str"),
        pytest.param(lambda: Engine(1.0), id="seed-float"),
        pytest.param(lambda: Engine(1, max_game_secs="60"), id="max_game_secs-str"),
        pytest.param(lambda: Engine(1, bot_seats=5), id="bot_seats-int"),
        pytest.param(lambda: Engine(1, bot_seats=["0"]), id="bot_seats-of-str"),
        pytest.param(lambda: Engine(1, bot_seats="0"), id="bot_seats-str"),
        pytest.param(lambda: Engine(1, bot_decide_every_ticks=None), id="decide-every-none"),
        pytest.param(lambda: Engine(1).advance("5"), id="ticks-str"),
        pytest.param(lambda: Engine(1).advance(2.0), id="ticks-float"),
        pytest.param(lambda: bot_match_hash("1"), id="bot_match_hash-seed-str"),
    ],
)
def test_wrong_type_raises_type_error(make: Callable[[], object]) -> None:
    with pytest.raises(TypeError):
        make()
