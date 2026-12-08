"""Match configs: the TOML file a match is played from."""

from pathlib import Path

import pytest

from moba_env import Engine
from moba_env.llm.config import (
    ROLES,
    TEAMS,
    MatchConfig,
    SeatConfig,
    load_config,
    parse_config,
)
from moba_env.llm.errors import ConfigError

# The plan's example, comments included.
EXAMPLE = """
seed = 7
decision_interval = 4.0     # game seconds; times 20 must be a whole number of ticks
max_game_secs = 2400

[teams.blue]
kind = "llm"
base_url = "https://openrouter.ai/api/v1"
model = "qwen/qwen3-235b-a22b-2507"
api_key_env = "OPENROUTER_API_KEY"
max_tokens = 4000
chat = true                 # team chat on for this team

[teams.blue.roles.support]  # optional per-role override of any seat key
kind = "bot"

[teams.red]
kind = "bot"
"""

STUBS = """
seed = 1

[teams.blue]
kind = "stub"
response = "{}"

[teams.red]
kind = "stub"
response = "{}"
"""


def test_parses_team_tables_and_role_overrides() -> None:
    config = parse_config(EXAMPLE)
    qwen = SeatConfig(
        kind="llm",
        label="qwen/qwen3-235b-a22b-2507",
        base_url="https://openrouter.ai/api/v1",
        model="qwen/qwen3-235b-a22b-2507",
        api_key_env="OPENROUTER_API_KEY",
        max_tokens=4000,
    )
    bot = SeatConfig(kind="bot", label="bot")
    assert config == MatchConfig(
        seed=7,
        decision_interval=4.0,
        max_game_secs=2400,
        history_decisions=3,
        auto_level=True,
        bot_decide_every_ticks=10,
        chat={"blue": True, "red": True},
        seats=[qwen, qwen, qwen, qwen, bot, bot, bot, bot, bot, bot],
        source_text=EXAMPLE,
    )
    assert (qwen.temperature, qwen.timeout_s, qwen.retries, qwen.extra) == (None, 120.0, 4, {})
    assert (qwen.input_price_per_mtok, qwen.output_price_per_mtok, qwen.response) == (None,) * 3


def test_every_key_reads() -> None:
    config = parse_config("""
        seed = 18446744073709551615
        decision_interval = 2.25
        max_game_secs = 600
        history_decisions = 0
        auto_level = false
        bot_decide_every_ticks = 5

        [teams.blue]
        kind = "llm"
        label = "Model A"
        base_url = "http://localhost:8000/v1"
        model = "a"
        temperature = 0.7
        max_tokens = 100
        timeout_s = 30
        retries = 0
        extra = { reasoning = { effort = "high" } }
        input_price_per_mtok = 0.2
        output_price_per_mtok = 0.6
        cached_input_price_per_mtok = 0.05
        chat = false

        [teams.red]
        kind = "stub"
        response = '{"standing_order": {"type": "push", "lane": "mid"}}'
        [teams.red.roles.jungle]
        label = "jungle stub"
    """)
    assert (config.seed, config.decision_interval, config.max_game_secs) == (2**64 - 1, 2.25, 600)
    assert (config.history_decisions, config.auto_level, config.bot_decide_every_ticks) == (
        0,
        False,
        5,
    )
    assert config.chat == {"blue": False, "red": True}
    assert config.seats[0] == SeatConfig(
        kind="llm",
        label="Model A",
        base_url="http://localhost:8000/v1",
        model="a",
        api_key_env=None,
        temperature=0.7,
        max_tokens=100,
        timeout_s=30.0,
        retries=0,
        extra={"reasoning": {"effort": "high"}},
        input_price_per_mtok=0.2,
        output_price_per_mtok=0.6,
        cached_input_price_per_mtok=0.05,
    )
    push = '{"standing_order": {"type": "push", "lane": "mid"}}'
    assert config.seats[5] == SeatConfig(kind="stub", label="stub", response=push)
    assert config.seats[6] == SeatConfig(kind="stub", label="jungle stub", response=push)


def test_ten_seats_in_seat_order() -> None:
    """Seat n is the catalog's seat n: Blue's roles in order, then Red's."""
    overrides = "".join(
        f'[teams.{team}.roles.{role}]\nresponse = "{team} {role}"\n'
        for team in TEAMS
        for role in ROLES
    )
    config = parse_config(STUBS + overrides)
    assert len(config.seats) == 10
    seats = Engine(1).catalog()["seats"]
    assert [s.response for s in config.seats] == [f"{s['team']} {s['role']}" for s in seats]


def test_labels_default_by_kind() -> None:
    """A label defaults to the model, `bot`, or `stub`. A role that gives its seat
    another kind, model, or base URL than its team's does not take the team's label,
    which names what the team's seats play, unless it sets its own."""
    config = parse_config("""
        seed = 1
        [teams.blue]
        kind = "llm"
        label = "Model A"
        base_url = "http://localhost:8000/v1"
        model = "a"
        [teams.blue.roles.top]
        kind = "bot"
        [teams.blue.roles.jungle]
        kind = "stub"
        response = "{}"
        [teams.blue.roles.mid]
        kind = "llm"
        model = "b"
        [teams.blue.roles.bot]
        kind = "bot"
        label = "scripted"
        [teams.red]
        kind = "llm"
        label = "qwen"
        base_url = "https://openrouter.ai/api/v1"
        model = "qwen/qwen3"
        [teams.red.roles.top]
        temperature = 0.3
        [teams.red.roles.jungle]
        base_url = "http://localhost:8000/v1"
        [teams.red.roles.mid]
        model = "inkling/x"
        label = "Inkling"
        [teams.red.roles.support]
        model = "inkling/x"
    """)
    labels = [seat.label for seat in config.seats]
    assert labels[:5] == ["bot", "stub", "b", "scripted", "Model A"]
    assert labels[5:] == ["qwen", "qwen/qwen3", "Inkling", "qwen", "inkling/x"]
    assert [seat.model for seat in config.seats[5:]] == ["qwen/qwen3"] * 2 + ["inkling/x"] + [
        "qwen/qwen3",
        "inkling/x",
    ]


def test_keys_that_do_not_apply_to_a_kind_are_dropped() -> None:
    """A bot role in an llm team keeps none of the model settings it inherits."""
    config = parse_config(EXAMPLE)
    assert config.seats[4] == SeatConfig(kind="bot", label="bot")
    assert config.seats[4].model is None and config.seats[4].max_tokens is None


@pytest.mark.parametrize(
    ("text", "path"),
    [
        ("sede = 1\n" + EXAMPLE, "sede"),
        (EXAMPLE.replace("[teams.red]", "[teams.green]\nkind = 'bot'\n[teams.red]"), "teams.green"),
        (EXAMPLE.replace("max_tokens", "max_tokenz"), "teams.blue.max_tokenz"),
        (EXAMPLE + "[teams.blue.roles.carry]\nkind = 'bot'\n", "teams.blue.roles.carry"),
        (EXAMPLE + '[teams.red.roles.top]\nmodle = "x"\n', "teams.red.roles.top.modle"),
        (EXAMPLE + "[teams.red.roles.mid]\nchat = false\n", "teams.red.roles.mid.chat"),
        (EXAMPLE + "[teams.red.roles.mid]\nroles = {}\n", "teams.red.roles.mid.roles"),
    ],
)
def test_unknown_key_raises_with_path(text: str, path: str) -> None:
    with pytest.raises(ConfigError, match=rf"^{path}: unknown key"):
        parse_config(text)


@pytest.mark.parametrize(
    ("text", "error"),
    [
        (EXAMPLE.replace("seed = 7", ""), "seed: missing"),
        ("seed = 1\n", "teams: missing"),
        (EXAMPLE.replace('[teams.red]\nkind = "bot"', ""), "teams.red: missing"),
        (EXAMPLE.replace('[teams.red]\nkind = "bot"', "[teams.red]"), "teams.red.kind: missing"),
        (EXAMPLE.replace("model = ", "label = "), "teams.blue.model: missing"),
        (EXAMPLE.replace("base_url = ", "label = "), "teams.blue.base_url: missing"),
        (
            STUBS.replace('response = "{}"\n\n[teams.red]', "[teams.red]"),
            "teams.blue.response: missing",
        ),
        (
            EXAMPLE + '[teams.red.roles.mid]\nkind = "llm"\nmodel = "m"\n',
            "teams.red.roles.mid.base_url: missing",
        ),
        ("seed = 1\nteams = 3\n", "teams: must be a table"),
        ("seed = 1\n[teams]\nblue = 3\n", "teams.blue: must be a table"),
        (EXAMPLE.replace('kind = "llm"', 'kind = "human"'), 'teams.blue.kind: must be "llm"'),
        (EXAMPLE.replace("4000", '"4000"'), "teams.blue.max_tokens: must be an integer"),
        (EXAMPLE.replace("4000", "0"), "teams.blue.max_tokens: must be an integer of at least 1"),
        (EXAMPLE.replace("seed = 7", "seed = -1"), "seed: must be an integer from 0 to"),
        (EXAMPLE.replace("seed = 7", "seed = 18446744073709551616"), "seed: must be an integer"),
        (EXAMPLE.replace("seed = 7", "seed = true"), "seed: must be an integer"),
        (EXAMPLE.replace("max_game_secs = 2400", "max_game_secs = 0"), "max_game_secs: must be"),
        (EXAMPLE.replace("chat = true", 'chat = "yes"'), "teams.blue.chat: must be true or false"),
        ("auto_level = 1\n" + EXAMPLE, "auto_level: must be true or false"),
        (EXAMPLE.replace("max_tokens", "temperature = nan\nmax_tokens"), "teams.blue.temperature"),
        (EXAMPLE.replace("max_tokens", "timeout_s = 0\nmax_tokens"), "teams.blue.timeout_s"),
        (
            EXAMPLE.replace("max_tokens", "extra = 1\nmax_tokens"),
            "teams.blue.extra: must be a table",
        ),
        (EXAMPLE.replace('"OPENROUTER_API_KEY"', "1"), "teams.blue.api_key_env: must be a string"),
        (
            EXAMPLE.replace("max_tokens", "input_price_per_mtok = 1.0\nmax_tokens"),
            "teams.blue: input_price_per_mtok and output_price_per_mtok go together",
        ),
        (
            EXAMPLE.replace("max_tokens", "cached_input_price_per_mtok = 0.1\nmax_tokens"),
            "teams.blue: cached_input_price_per_mtok needs input_price_per_mtok",
        ),
        (
            EXAMPLE.replace("max_tokens", "cached_input_price_per_mtok = -1\nmax_tokens"),
            "teams.blue.cached_input_price_per_mtok: must be",
        ),
        ("seed = ", "not valid TOML"),
        (
            EXAMPLE.replace("https://openrouter.ai/api/v1", "ftp://x"),
            "teams.blue.base_url: must be an http(s) URL with a host",
        ),
        (EXAMPLE.replace("https://openrouter.ai/api/v1", "http://"), "teams.blue.base_url: must"),
        (
            EXAMPLE.replace("https://openrouter.ai/api/v1", "http://\\u0000"),
            "teams.blue.base_url: not",
        ),
        (
            EXAMPLE + '[teams.red.roles.mid]\nkind = "llm"\nmodel = "m"\nbase_url = "x"\n',
            "teams.red.roles.mid.base_url: must be an http(s) URL",
        ),
        (
            EXAMPLE.replace("max_tokens", "extra = { when = 1979-05-27T07:32:00Z }\nmax_tokens"),
            "teams.blue.extra.when: is not JSON",
        ),
        (
            EXAMPLE.replace("max_tokens", "extra = { a = { b = nan } }\nmax_tokens"),
            "teams.blue.extra.a: is not JSON",
        ),
        (
            EXAMPLE.replace("max_tokens", 'extra = { model = "other" }\nmax_tokens'),
            "teams.blue.extra.model: the adapter sets the model itself",
        ),
        (
            EXAMPLE.replace("max_tokens", "extra = { messages = [] }\nmax_tokens"),
            "teams.blue.extra.messages: the adapter sets the messages itself",
        ),
        (
            EXAMPLE + "[teams.blue.roles.mid]\nextra = { stream = true }\n",
            "teams.blue.roles.mid.extra.stream: the adapter reads one JSON response",
        ),
    ],
)
def test_bad_config_raises_with_path(text: str, error: str) -> None:
    with pytest.raises(ConfigError) as raised:
        parse_config(text)
    assert str(raised.value).startswith(error), str(raised.value)


@pytest.mark.parametrize(
    ("text", "error"),
    [
        (
            EXAMPLE.replace(
                'kind = "bot"\n\n[teams.red]', 'kind = "bot"\ntemperature = 0.3\n[teams.red]'
            ),
            "teams.blue.roles.support.temperature: bot seats do not use it",
        ),
        (EXAMPLE + 'model = "m"\n', "teams.red.model: bot seats do not use it"),
        (STUBS.replace('response = "{}"', 'response = "{}"\nretries = 1', 1), "teams.blue.retries"),
        (EXAMPLE.replace("max_tokens", 'response = "{}"\nmax_tokens'), "teams.blue.response: llm"),
        (STUBS + "[teams.red.roles.bot]\nmax_tokens = 9\n", "teams.red.roles.bot.max_tokens: stub"),
    ],
)
def test_a_key_its_own_kind_does_not_use_raises(text: str, error: str) -> None:
    """A team or role table sets only keys its own kind uses; only inherited keys may go
    unused."""
    with pytest.raises(ConfigError) as raised:
        parse_config(text)
    assert str(raised.value).startswith(error), str(raised.value)


@pytest.mark.parametrize("interval", [4.01, 0.01, 0.0, -4.0, 1e-12])
def test_decision_interval_must_be_whole_ticks(interval: float) -> None:
    with pytest.raises(ConfigError, match=r"^decision_interval: "):
        parse_config(EXAMPLE.replace("4.0 ", f"{interval!r} "))


@pytest.mark.parametrize(("interval", "shown"), [(0.05, "0.05"), (2.25, "2.25"), (6, "6")])
def test_decision_interval_in_whole_ticks_reads(interval: float, shown: str) -> None:
    assert parse_config(EXAMPLE.replace("4.0 ", f"{shown} ")).decision_interval == interval


def test_load_config_keeps_the_text(tmp_path: Path) -> None:
    path = tmp_path / "match.toml"
    path.write_text(EXAMPLE, encoding="utf-8")
    config = load_config(path)
    assert config == parse_config(EXAMPLE)
    assert config.source_text == EXAMPLE
    with pytest.raises(ConfigError, match="missing.toml"):
        load_config(tmp_path / "missing.toml")


def test_load_config_says_once_which_file_it_cannot_read_and_why(tmp_path: Path) -> None:
    missing = tmp_path / "missing.toml"
    with pytest.raises(ConfigError) as e:
        load_config(missing)
    assert str(e.value) == f"cannot read {missing}: No such file or directory"
    latin = tmp_path / "latin.toml"
    latin.write_bytes("seed = 1 # café".encode("latin-1"))
    with pytest.raises(ConfigError) as e:
        load_config(latin)
    assert str(e.value).startswith(f"cannot read {latin}: 'utf-8' codec can't decode byte 0xe9")


def test_roles_and_teams_are_the_engine_seats() -> None:
    seats = Engine(1).catalog()["seats"]
    assert [(s["team"], s["role"]) for s in seats] == [(t, r) for t in TEAMS for r in ROLES]
