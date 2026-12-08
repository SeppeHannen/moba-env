"""The `moba-env` command line, run as a person would run it: a match into a directory,
its replay verified, and the exit code and one-line message of each way it can fail."""

import itertools
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import threading
import time
from collections.abc import Callable, Iterator
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import pytest

from moba_env import HARNESS_VERSION
from moba_env.__main__ import _wall, main
from moba_env.llm.players import Clocks
from moba_env.replay import verify_replay

ROOT = Path(__file__).resolve().parents[2]
MATCHES = ROOT / "matches"
# The console script `uv sync` installs beside the interpreter.
MOBA_ENV = shutil.which("moba-env", path=Path(sys.executable).parent)
# A progress row: the game time on a whole minute, then numbers.
PROGRESS = re.compile(r"^ *(\d+:\d\d)(?: +\d+)+$")
PUSH_MID = '{"standing_order": {"type": "push", "lane": "mid"}}'


def moba_env(*args: object, env: dict[str, str] | None = None) -> subprocess.CompletedProcess[str]:
    assert MOBA_ENV is not None, "the moba-env script is not installed"
    return subprocess.run(
        [MOBA_ENV, *map(str, args)],
        check=False,
        capture_output=True,
        text=True,
        timeout=300,
        env=env,
    )


def short(name: str, tmp_path: Path, secs: int = 300) -> Path:
    """A copy of `matches/<name>` with its `max_game_secs` set to `secs`."""
    text, n = re.subn(
        r"(?m)^max_game_secs = \d+", f"max_game_secs = {secs}", (MATCHES / name).read_text()
    )
    assert n == 1
    path = tmp_path / name
    path.write_text(text)
    return path


def one_line(text: str) -> str:
    """`text`, which must be a single line with no traceback."""
    assert "Traceback" not in text
    assert text.endswith("\n") and text.count("\n") == 1, text
    return text.rstrip("\n")


@pytest.fixture(scope="module")
def bots_run(tmp_path_factory: pytest.TempPathFactory) -> tuple[Path, str]:
    """A 5-minute bot match run with `moba-env run`: its directory and what it printed."""
    tmp_path = tmp_path_factory.mktemp("bots")
    out = tmp_path / "out"
    run = moba_env("run", short("bots.toml", tmp_path), "--out", out)
    assert run.returncode == 0, run.stderr
    assert run.stderr == ""
    return out, run.stdout


def test_cli_runs_bots_and_verifies(bots_run: tuple[Path, str]) -> None:
    out, printed = bots_run
    lines = printed.splitlines()
    rows = [m[1] for line in lines if (m := PROGRESS.match(line))]
    assert rows == ["1:00", "2:00", "3:00", "4:00", "5:00"]
    # No model plays, so the rows have no model counts, which would all be 0.
    assert lines[3].split() == ["time", "blue", "red", "blue", "red"]
    assert all(len(line.split()) == 5 for line in lines if PROGRESS.match(line))
    result = json.loads((out / "result.json").read_text())
    assert result["end_reason"] == "time_cap"
    winner = "draw" if result["winner"] is None else f"{result['winner'].title()} wins"
    assert f"seed 1: {winner} (time cap) at 5:00, balance version" in printed
    for seat in result["seats"]:
        kda = f"{seat['kills']}/{seat['deaths']}/{seat['assists']}"
        row = next(line for line in lines if line.startswith(f"{seat['seat']}  "))
        assert row.split()[:6] == [
            str(seat["seat"]),
            seat["team"].title(),
            seat["role"].title(),
            seat["champion"].title(),
            "bot",
            kda,
        ]
    assert sorted(p.name for p in out.iterdir()) == [
        "config.toml",
        "replay.jsonl",
        "result.json",
        "transcripts",
    ]

    verify = moba_env("verify", out / "replay.jsonl")
    assert verify.returncode == 0, verify.stderr
    assert verify.stderr == ""
    assert one_line(verify.stdout) == (
        f"{out / 'replay.jsonl'}: ok, 6000 ticks (5:00) reproduced, 601 snapshots checked,"
        " 0 transcript lines checked"
    )


def model_table(printed: str) -> list[list[str]]:
    """The cells of each row in the summary's table of model seats, but the latencies."""
    lines = printed.splitlines()
    start = next(i for i, line in enumerate(lines) if line.startswith("seat  decisions"))
    rows = [re.split(" {2,}", line.strip()) for line in lines[start:]]
    header = "seat|decisions|timeouts|rate-limited|failed|invalid|capped|rejected|chat"
    assert rows[0] == (header + "|tokens in|tokens out|cost|latency|p95").split("|")
    return [row[:12] for row in itertools.takewhile(lambda row: row != [""], rows[1:])]


# How a local endpoint answers a request, by its JSON body: the status, the JSON reply,
# and the seconds it waits first.
Respond = Callable[[dict[str, object]], tuple[int, object, float]]


@contextmanager
def serving(respond: Respond) -> Iterator[str]:
    """The base URL of an OpenAI-compatible endpoint on this machine that answers each
    request as `respond` says."""

    class Handler(BaseHTTPRequestHandler):
        def do_POST(self) -> None:
            status, reply, delay = respond(
                json.loads(self.rfile.read(int(self.headers["Content-Length"])))
            )
            time.sleep(delay)
            body = json.dumps(reply).encode()
            try:
                self.send_response(status)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)
            except OSError:
                pass  # The client gave up first.

        def log_message(self, *args: object) -> None:
            pass

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        yield f"http://127.0.0.1:{server.server_address[1]}/v1"
    finally:
        server.shutdown()
        server.server_close()


def push_mid(usage: dict[str, int] | None = None) -> dict[str, object]:
    reply: dict[str, object] = {"choices": [{"message": {"content": PUSH_MID}}]}
    return reply if usage is None else {**reply, "usage": usage}


def seat_of(body: dict[str, object]) -> int:
    """The seat a request is for, by its system prompt's first words."""
    messages = body["messages"]
    assert isinstance(messages, list)
    m = re.match(r"You are seat (\d)", messages[0]["content"])
    assert m is not None
    return int(m[1])


def test_cli_counts_each_way_a_call_brings_no_decision(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    """Blue's llm seats call an endpoint that fails the top laner's first request, makes
    the jungler wait past its timeout, rate-limits the mid laner past its timeout, and
    cuts each of the bot laner's replies at the output cap; the stub support replies with
    no JSON. The failed call is made again in its round, so it costs no decision; the
    progress rows and the summary count each way apart."""
    failed_once = threading.Event()
    cut = {"choices": [{"message": {"content": PUSH_MID[:20]}, "finish_reason": "length"}]}

    def respond(body: dict[str, object]) -> tuple[int, object, float]:
        seat = seat_of(body)
        if seat == 0 and not failed_once.is_set():
            failed_once.set()
            return 503, {"error": "overloaded"}, 0.0
        if seat == 1:
            return 200, push_mid(), 1.0
        if seat == 2:
            return 429, {"error": "slow down"}, 0.0
        if seat == 3:
            return 200, cut, 0.0
        return 200, push_mid(), 0.0

    async def instant(secs: float) -> None:
        pass

    with serving(respond) as base_url:
        config = tmp_path / "failing.toml"
        config.write_text(
            "seed = 1\nmax_game_secs = 60\n\n"
            f'[teams.blue]\nkind = "llm"\nlabel = "flaky"\nbase_url = "{base_url}"\n'
            'model = "m"\nretries = 0\n\n[teams.blue.roles.jungle]\ntimeout_s = 0.2\n\n'
            "[teams.blue.roles.mid]\ntimeout_s = 0.2\nretries = 1\n\n"
            '[teams.blue.roles.support]\nkind = "stub"\nresponse = "no json here"\n\n'
            '[teams.red]\nkind = "bot"\n'
        )
        out = tmp_path / "out"
        argv = ["run", str(config), "--out", str(out), "--no-preflight"]
        code = main(argv, clocks=Clocks(sleep=instant))
    printed = capsys.readouterr()
    assert code == 0, printed.err
    assert printed.err == ""
    rows = [line.split() for line in printed.out.splitlines() if PROGRESS.match(line)]
    assert [(row[0], row[5:]) for row in rows] == [("1:00", ["75", "15", "15", "1", "15", "15"])]
    # The round the failed call is made again in says it waits, and when it answered.
    seat_0 = f"seat 0 (m at {base_url})"
    error = 'gave up after 1 attempt; last error: HTTP 503: {"error": "overloaded"}'
    waiting = f"0:00 waiting on {seat_0}: {error}; trying again for up to 15 min"
    notices = [line for line in printed.out.splitlines() if line.startswith("0:00 ")]
    assert notices[0] == waiting and len(notices) == 2
    assert re.fullmatch(rf"0:00 {re.escape(seat_0)} answered again after \d+ s", notices[1])
    assert re.search(
        r"\(time cap\) at 1:00, balance version \d+, played in \d+\.\d s\n", printed.out
    )
    # decisions, timeouts, rate-limited, failed, invalid, capped
    seats = {
        0: ["15", "0", "0", "1", "0", "0"],
        1: ["15", "15", "0", "0", "0", "0"],
        2: ["15", "0", "15", "0", "0", "0"],
        3: ["15", "0", "0", "0", "0", "15"],
        4: ["15", "0", "0", "0", "15", "0"],
    }
    assert model_table(printed.out) == [
        [str(seat), *counts, "0", "0", "-", "-", "-"] for seat, counts in seats.items()
    ]
    first_call = json.loads((out / "transcripts" / "seat-0.jsonl").read_text().splitlines()[0])
    assert first_call["text"] == PUSH_MID
    (failed,) = first_call["failed_attempts"]
    assert (
        failed["error"] == 'gave up after 1 attempt; last error: HTTP 503: {"error": "overloaded"}'
    )
    capped = json.loads((out / "transcripts" / "seat-3.jsonl").read_text().splitlines()[1])
    assert capped["finish_reason"] == "length"
    assert "0:00 invalid: your reply hit the output token cap" in capped["user_message"]


REFUSED = {"error": {"message": "Unsupported parameter: reasoning_effort"}}


def refuses_reasoning_effort(body: dict[str, object]) -> tuple[int, object, float]:
    """A provider that refuses a parameter it does not support."""
    return (400, REFUSED, 0.0) if "reasoning_effort" in body else (200, push_mid(), 0.0)


@pytest.mark.parametrize("preflight", [True, False], ids=["preflight", "no preflight"])
def test_cli_refused_calls_exit_1(tmp_path: Path, preflight: bool) -> None:
    """Blue's llm seats send a parameter their endpoint refuses. The preflight, sending
    the seats' real request, stops the match before it starts; without it, the first
    round aborts the match, which `result.json` says, and whose replay verifies."""
    with serving(refuses_reasoning_effort) as base_url:
        config = tmp_path / "refused.toml"
        config.write_text(
            "seed = 1\nmax_game_secs = 60\n\n"
            f'[teams.blue]\nkind = "llm"\nbase_url = "{base_url}"\nmodel = "m"\n'
            'extra = { reasoning_effort = "high" }\n\n[teams.red]\nkind = "bot"\n'
        )
        out = tmp_path / "out"
        run = moba_env("run", config, "--out", out, *([] if preflight else ["--no-preflight"]))
    refused = f"seats 0, 1, 2, 3, 4 (m at {base_url}): HTTP 400: {json.dumps(REFUSED)}"
    assert run.returncode == 1
    if preflight:
        assert one_line(run.stderr) == f"error: preflight failed: {refused}"
        assert run.stdout == "preflight: checking 1 endpoint\n"
        assert list(out.iterdir()) == []
        return
    assert one_line(run.stderr) == (
        f"error: the match was aborted at 0:00: model calls refused: {refused};"
        f" {out} holds the match so far"
    )
    assert "seed 1:" not in run.stdout
    result = json.loads((out / "result.json").read_text())
    assert (result["end_reason"], result["abort_reason"]) == (
        "aborted",
        f"EndpointError: model calls refused: {refused}",
    )
    verify = moba_env("verify", out / "replay.jsonl")
    assert verify.returncode == 0, verify.stderr
    assert one_line(verify.stdout) == (
        f"{out / 'replay.jsonl'}: ok, 0 ticks (0:00) reproduced, 1 snapshot checked,"
        " 0 transcript lines checked"
    )


@pytest.fixture
def endpoint() -> Iterator[str]:
    """The base URL of an OpenAI-compatible endpoint on this machine. It answers every
    request at once with a push mid, 2,000 prompt tokens, and 500 completion tokens."""
    reply = push_mid({"prompt_tokens": 2000, "completion_tokens": 500})
    with serving(lambda _: (200, reply, 0.0)) as base_url:
        yield base_url


def test_cli_sums_tokens_and_cost(tmp_path: Path, endpoint: str) -> None:
    """Blue's llm seats call an endpoint that answers each with the same tokens; their
    prices differ, so the summary shows each way of printing a cost."""
    config = tmp_path / "priced.toml"
    config.write_text(
        "seed = 1\nmax_game_secs = 60\n\n"
        f'[teams.blue]\nkind = "llm"\nlabel = "local"\nbase_url = "{endpoint}"\nmodel = "m"\n'
        "input_price_per_mtok = 10.0\noutput_price_per_mtok = 40.0\n\n"
        "[teams.blue.roles.top]\ninput_price_per_mtok = 0.01\noutput_price_per_mtok = 0.01\n\n"
        "[teams.blue.roles.jungle]\ninput_price_per_mtok = 0\noutput_price_per_mtok = 0\n\n"
        '[teams.red]\nkind = "bot"\n'
    )
    run = moba_env("run", config, "--out", tmp_path / "out")
    assert run.returncode == 0, run.stderr
    assert run.stderr == ""
    assert run.stdout.startswith("preflight: checking 1 endpoint\nBlue local vs Red bot, seed 1,")
    rows = [line.split() for line in run.stdout.splitlines() if PROGRESS.match(line)]
    assert [(row[0], row[5:]) for row in rows] == [("1:00", ["75", "0", "0", "0", "0", "0"])]
    # 15 calls each: 30,000 prompt and 7,500 completion tokens, so $0.60 at 10 and 40
    # dollars a million, $0.000375 at a cent a million, and nothing at no price.
    assert model_table(run.stdout) == [
        [str(seat), "15", "0", "0", "0", "0", "0", "0", "0", "30,000", "7,500", cost]
        for seat, cost in [(0, "<$0.01"), (1, "$0.00"), (2, "$0.60"), (3, "$0.60"), (4, "$0.60")]
    ]


@pytest.mark.parametrize(
    ("secs", "shown"),
    [(4.24, "4.2 s"), (59.94, "59.9 s"), (60, "1 min 0 s"), (185.7, "3 min 5 s")]
    + [(3599.9, "59 min 59 s"), (3600, "1 h 0 min"), (3725, "1 h 2 min")],
)
def test_wall_time_reads_in_seconds_minutes_or_hours(secs: float, shown: str) -> None:
    """How long a match took to play, which only a long match shows in minutes or hours."""
    assert _wall(secs) == shown


def lid_closed(awake: float, asleep: float) -> Clocks:
    """Clocks over which a match plays for `awake` seconds while the machine sleeps for
    `asleep` more: each reads its start once, then its end ever after."""

    def clock(start: float, elapsed: float) -> Callable[[], float]:
        reads = itertools.count()
        return lambda: start if next(reads) == 0 else start + elapsed

    return Clocks(wall=clock(1.8e9, awake + asleep), steady=clock(100.0, awake))


@pytest.mark.parametrize(
    ("asleep", "played"),
    [(1800, "played in 2 h 10 min, 1 h 40 min awake"), (5, "played in 1 h 40 min")],
    ids=["slept", "awake"],
)
def test_cli_says_how_long_the_match_took_and_how_long_it_was_awake(
    tmp_path: Path, capsys: pytest.CaptureFixture[str], asleep: float, played: str
) -> None:
    """With the lid closed for half an hour of a match, "played in" counts the half hour,
    and adds the time awake; under the sleep gap, as with NTP, it shows only the first."""
    config = short("bots.toml", tmp_path, 60)
    code = main(
        ["run", str(config), "--out", str(tmp_path / "out")], clocks=lid_closed(6000, asleep)
    )
    assert code == 0
    assert f", {played}\n" in capsys.readouterr().out


@pytest.mark.parametrize(
    ("config", "message"),
    [
        ('seed = 1\ncolour = "blue"\n', "error: colour: unknown key"),
        ("seed = 1\n[teams.blue]\nkind = 'bot'\n", "error: teams.red: missing"),
        ("seed = \n", "error: not valid TOML: Invalid value (at line 1, column 8)"),
        (None, "error: cannot read {path}: No such file or directory"),
    ],
    ids=["unknown key", "missing key", "not TOML", "no file"],
)
def test_cli_config_error_exits_1(tmp_path: Path, config: str | None, message: str) -> None:
    path = tmp_path / "match.toml"
    if config is not None:
        path.write_text(config)
    out = tmp_path / "out"
    run = moba_env("run", path, "--out", out)
    assert run.returncode == 1
    assert one_line(run.stderr) == message.format(path=path)
    assert run.stdout == ""
    assert not out.exists()


# The variables that hold the keys of the model configs in `matches/`.
KEY_VARS = ("QWEN_API_KEY", "INKLING_API_KEY", "OPENROUTER_API_KEY")


@pytest.mark.parametrize(
    ("config", "flags", "printed", "message"),
    [
        (
            "qwen-vs-inkling.toml",
            [],
            "preflight: checking 2 endpoints\n",
            (
                'error: seats 0, 1, 2, 3, 4: api key env var "QWEN_API_KEY" is not set;'
                ' seats 5, 6, 7, 8, 9: api key env var "INKLING_API_KEY" is not set'
            ),
        ),
        (
            "qwen-vs-inkling.toml",
            ["--no-preflight"],
            "",
            'error: seat 0: api key env var "QWEN_API_KEY" is not set',
        ),
        (
            "first-match.toml",
            [],
            "preflight: checking 2 endpoints\n",
            (
                "error: seats 0, 1, 2, 3, 4, 5, 6, 7, 8, 9:"
                ' api key env var "OPENROUTER_API_KEY" is not set'
            ),
        ),
        (
            "first-match.toml",
            ["--no-preflight"],
            "",
            'error: seat 0: api key env var "OPENROUTER_API_KEY" is not set',
        ),
    ],
    ids=["template", "template, no preflight", "first match", "first match, no preflight"],
)
def test_cli_preflight_error_exits_1(
    tmp_path: Path, config: str, flags: list[str], printed: str, message: str
) -> None:
    """A model config, run before its keys are exported, stops before the match starts:
    the template, and the first match, whose two endpoints share one key. The preflight
    says first what it checks, as it can take as long as a call."""
    env = {k: v for k, v in os.environ.items() if k not in KEY_VARS}
    out = tmp_path / "out"
    run = moba_env("run", MATCHES / config, "--out", out, *flags, env=env)
    assert run.returncode == 1
    assert one_line(run.stderr) == message
    assert run.stdout == printed
    assert list(out.iterdir()) == []


def test_cli_refuses_non_empty_out_dir(tmp_path: Path) -> None:
    out = tmp_path / "out"
    out.mkdir()
    (out / "notes.txt").write_text("keep me")
    run = moba_env("run", MATCHES / "bots.toml", "--out", out)
    assert run.returncode == 1
    assert one_line(run.stderr) == f"error: {out} is not empty"
    assert run.stdout == ""
    assert [p.name for p in out.iterdir()] == ["notes.txt"]
    assert (out / "notes.txt").read_text() == "keep me"


def test_cli_refuses_an_out_path_that_is_a_file(tmp_path: Path) -> None:
    out = tmp_path / "afile"
    out.write_text("keep me")
    run = moba_env("run", MATCHES / "bots.toml", "--out", out)
    assert run.returncode == 1
    assert one_line(run.stderr) == f"error: {out} is not a directory"
    assert run.stdout == ""
    assert out.read_text() == "keep me"


def test_cli_verify_failure_exits_1(bots_run: tuple[Path, str], tmp_path: Path) -> None:
    lines = [json.loads(line) for line in (bots_run[0] / "replay.jsonl").read_text().splitlines()]
    n = next(
        i for i, line in enumerate(lines) if line["type"] == "snapshot" and line["tick"] == 1200
    )
    lines[n]["hash"] += 1
    tampered = tmp_path / "replay.jsonl"
    tampered.write_text("".join(json.dumps(line, separators=(",", ":")) + "\n" for line in lines))

    run = moba_env("verify", tampered)
    assert run.returncode == 1
    assert run.stdout == ""
    assert one_line(run.stderr).startswith(
        f"{tampered}: does not verify, 1190 ticks (0:59) reproduced, 120 snapshots checked:"
        f" line {n + 1}: "
    )

    missing = moba_env("verify", tmp_path / "none.jsonl")
    assert missing.returncode == 1
    assert one_line(missing.stderr).startswith(f"error: cannot read {tmp_path / 'none.jsonl'}: ")


def test_cli_verify_checks_the_transcripts_beside_the_replay(tmp_path: Path) -> None:
    """In a match directory the transcripts are checked too, so one changed after the
    match does not verify; a replay on its own is checked alone, and `verify` says so."""
    out = tmp_path / "out"
    assert moba_env("run", short("stub.toml", tmp_path, 60), "--out", out).returncode == 0
    replay = out / "replay.jsonl"
    run = moba_env("verify", replay)
    assert run.returncode == 0, run.stderr
    assert one_line(run.stdout) == (
        f"{replay}: ok, 1200 ticks (1:00) reproduced, 121 snapshots checked,"
        " 75 transcript lines checked"
    )

    alone = tmp_path / "alone" / "replay.jsonl"
    alone.parent.mkdir()
    alone.write_bytes(replay.read_bytes())
    run = moba_env("verify", alone)
    assert run.returncode == 0, run.stderr
    assert one_line(run.stdout) == (
        f"{alone}: ok, 1200 ticks (1:00) reproduced, 121 snapshots checked,"
        " no transcripts beside it to check"
    )

    transcript = out / "transcripts" / "seat-2.jsonl"
    calls = [json.loads(line) for line in transcript.read_text().splitlines()]
    calls[3]["text"] = '{"standing_order": {"type": "push", "lane": "top"}}'
    transcript.write_text("".join(json.dumps(call) + "\n" for call in calls))
    run = moba_env("verify", replay)
    assert run.returncode == 1
    assert one_line(run.stderr) == (
        f"{replay}: does not verify, 1200 ticks (1:00) reproduced, 121 snapshots checked:"
        " transcripts/seat-2.jsonl line 4: its decision's standing_order is"
        ' {"type":"push","lane":"mid"}, and its text reads as {"type":"push","lane":"top"}'
    )

    # A version no harness up to this one had is a mismatch at the header, as is none.
    lines = [json.loads(line) for line in replay.read_text().splitlines()]
    for version in (HARNESS_VERSION + 1, None):
        if version is None:
            del lines[0]["harness_version"]
            shown = "no harness version"
        else:
            lines[0]["harness_version"] = version
            shown = f"harness version {version}"
        replay.write_text("".join(json.dumps(line) + "\n" for line in lines))
        run = moba_env("verify", replay)
        assert run.returncode == 1
        assert one_line(run.stderr) == (
            f"{replay}: does not verify, 0 ticks (0:00) reproduced, 0 snapshots checked:"
            f" line 1: recorded with {shown}, which this build never had:"
            f" it is at version {HARNESS_VERSION}"
        )


def test_cli_verify_says_in_its_ok_line_that_an_older_harness_s_replies_were_not_read_again(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    """For a build at version 2, a match recorded at version 1 verifies, and the ok line
    itself says its replies were not read again."""
    out = tmp_path / "out"
    assert moba_env("run", short("stub.toml", tmp_path, 60), "--out", out).returncode == 0
    monkeypatch.setattr("moba_env.replay.HARNESS_VERSION", 2)
    replay = out / "replay.jsonl"
    assert main(["verify", str(replay)]) == 0
    assert capsys.readouterr().out == (
        f"{replay}: ok, 1200 ticks (1:00) reproduced, 121 snapshots checked,"
        " 75 transcript lines checked;"
        " transcripts recorded with harness version 1, this is 2: not re-parsed\n"
    )


@pytest.mark.parametrize(
    ("signum", "exit_code", "interrupted"),
    [
        (signal.SIGINT, 130, "interrupted"),
        (signal.SIGTERM, 143, "interrupted by SIGTERM"),
        (signal.SIGHUP, 129, "interrupted by SIGHUP"),
    ],
    ids=["SIGINT", "SIGTERM", "SIGHUP"],
)
@pytest.mark.parametrize("name", ["bots.toml", "stub.toml"])
def test_cli_signal_aborts_the_match_and_leaves_a_valid_out_dir(
    tmp_path: Path, name: str, signum: signal.Signals, exit_code: int, interrupted: str
) -> None:
    """Ctrl-C, `kill`, or a closed terminal mid-match aborts it: the files say so, the
    replay verifies to where it stopped, and the exit code is 128 plus the signal's
    number. A bot match never waits on a model, so it must stop just as soon."""
    assert MOBA_ENV is not None
    out = tmp_path / "out"
    with subprocess.Popen(
        [MOBA_ENV, "run", str(MATCHES / name), "--out", str(out)],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    ) as run:
        assert run.stdout is not None
        for line in run.stdout:
            if PROGRESS.match(line):
                break
        run.send_signal(signum)
        rest, stderr = run.communicate(timeout=60)
    assert run.returncode == exit_code, stderr
    result = json.loads((out / "result.json").read_text())
    assert result["end_reason"] == "aborted"
    assert result["duration_secs"] < 2400
    assert one_line(stderr).startswith(f"{interrupted}: the match was aborted at ")
    assert f"{out} holds the match so far" in stderr
    assert "seed 1:" not in rest
    report = verify_replay(out / "replay.jsonl")
    assert report.ok, report.mismatches
    assert report.ticks > 0


@pytest.mark.parametrize("name", ["bots.toml", "stub.toml"])
def test_cli_plays_on_when_nothing_reads_its_output(tmp_path: Path, name: str) -> None:
    """As in `moba-env run ... | head -1`: once its output pipe is closed, the match plays
    on to its end, recorded but not printed, and the run exits with 0, saying nothing."""
    assert MOBA_ENV is not None
    out = tmp_path / "out"
    with subprocess.Popen(
        [MOBA_ENV, "run", str(short(name, tmp_path, 180)), "--out", str(out)],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    ) as run:
        assert run.stdout is not None and run.stderr is not None
        first = run.stdout.readline()
        run.stdout.close()
        stderr = run.stderr.read()
        run.wait(timeout=300)
    assert first.startswith("Blue ")
    assert (run.returncode, stderr) == (0, "")
    result = json.loads((out / "result.json").read_text())
    assert (result["end_reason"], result["duration_secs"]) == ("time_cap", 180.0)
    report = verify_replay(out / "replay.jsonl")
    assert report.ok, report.mismatches


def test_cli_leaves_an_ignored_sighup_ignored(tmp_path: Path) -> None:
    """Under `nohup`, which ignores SIGHUP, a closed terminal does not stop the match."""
    assert MOBA_ENV is not None
    out = tmp_path / "out"
    with subprocess.Popen(
        ["nohup", MOBA_ENV, "run", str(short("bots.toml", tmp_path, 120)), "--out", str(out)],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    ) as run:
        assert run.stdout is not None
        for line in run.stdout:
            if PROGRESS.match(line):
                break
        run.send_signal(signal.SIGHUP)
        rest, stderr = run.communicate(timeout=60)
    assert run.returncode == 0, stderr
    assert "seed 1: " in rest
    assert json.loads((out / "result.json").read_text())["end_reason"] == "time_cap"


# `moba-env` on a disk that fills up as the snapshot at tick 1200 is written: that write
# fails, and then so does `result.json`'s.
DISK_FULL = """
import errno, os, sys
from moba_env.llm.record import FileRecorder

full = False

def snapshot(original):
    def patched(self, snap):
        global full
        full = full or snap["tick"] == 1200
        if full:
            raise OSError(errno.ENOSPC, os.strerror(errno.ENOSPC))
        original(self, snap)
    return patched

def write_result(original):
    def patched(self, result):
        if full:
            part = str(self.out_dir / "result.json.part")
            raise OSError(errno.ENOSPC, os.strerror(errno.ENOSPC), part)
        original(self, result)
    return patched

FileRecorder.snapshot = snapshot(FileRecorder.snapshot)
FileRecorder._write_result = write_result(FileRecorder._write_result)
from moba_env.__main__ import main
sys.exit(main(sys.argv[1:]))
"""


def test_cli_full_disk_exits_1_with_one_line(tmp_path: Path) -> None:
    """A disk that fills up mid-match aborts it with one line naming the error, and that
    `result.json` could not be written either; what could be written of the replay is,
    and verifies."""
    script = tmp_path / "disk_full.py"
    script.write_text(DISK_FULL)
    out = tmp_path / "out"
    run = subprocess.run(
        [sys.executable, script, "run", MATCHES / "bots.toml", "--out", out],
        check=False,
        capture_output=True,
        text=True,
        timeout=120,
    )
    assert run.returncode == 1
    assert one_line(run.stderr) == (
        f"error: the match was aborted at 0:59: cannot write to {out}: No space left on device;"
        " recording the abort failed too: OSError: [Errno 28] No space left on device:"
        f" '{out / 'result.json.part'}'"
    )
    assert not (out / "result.json").exists()
    report = verify_replay(out / "replay.jsonl")
    assert (report.ok, report.ticks) == (True, 1190)


# `moba-env` on a disk that fills up as the match is aborted: `FileRecorder.abort`
# writes nothing.
ABORT_FAILS = """
import errno, os, sys
from moba_env.llm.record import FileRecorder

def abort(self, reason, result):
    part = str(self.out_dir / "result.json.part")
    raise OSError(errno.ENOSPC, os.strerror(errno.ENOSPC), part)

FileRecorder.abort = abort
from moba_env.__main__ import main
sys.exit(main(sys.argv[1:]))
"""


def abort_fails(tmp_path: Path, config: Path, out: Path) -> subprocess.Popen[str]:
    script = tmp_path / "abort_fails.py"
    script.write_text(ABORT_FAILS)
    return subprocess.Popen(
        [sys.executable, script, "run", config, "--out", out, "--no-preflight"],
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )


def test_cli_says_when_recording_a_refused_match_s_abort_failed(tmp_path: Path) -> None:
    """The match is aborted as its calls are refused, and the abort cannot be recorded:
    the one line says both, and does not claim the directory holds the match."""
    with serving(lambda _: (401, {"error": "bad key"}, 0.0)) as base_url:
        config = tmp_path / "refused.toml"
        config.write_text(
            "seed = 1\nmax_game_secs = 60\n"
            f'[teams.blue]\nkind = "llm"\nbase_url = "{base_url}"\nmodel = "m"\n'
            '[teams.red]\nkind = "bot"\n'
        )
        out = tmp_path / "out"
        with abort_fails(tmp_path, config, out) as run:
            _, stderr = run.communicate(timeout=60)
    assert run.returncode == 1
    assert one_line(stderr) == (
        "error: the match was aborted at 0:00: model calls refused: seats 0, 1, 2, 3, 4"
        f' (m at {base_url}): HTTP 401: {{"error": "bad key"}}; recording the abort failed'
        f" too: OSError: [Errno 28] No space left on device: '{out / 'result.json.part'}'"
    )


@pytest.mark.parametrize(
    ("signum", "interrupted"),
    [(signal.SIGINT, "interrupted"), (signal.SIGTERM, "interrupted by SIGTERM")],
    ids=["SIGINT", "SIGTERM"],
)
def test_cli_says_when_recording_a_stopped_match_s_abort_failed(
    tmp_path: Path, signum: signal.Signals, interrupted: str
) -> None:
    out = tmp_path / "out"
    with abort_fails(tmp_path, MATCHES / "bots.toml", out) as run:
        assert run.stdout is not None
        for line in run.stdout:
            if PROGRESS.match(line):
                break
        run.send_signal(signum)
        _, stderr = run.communicate(timeout=60)
    assert run.returncode == 128 + signum, stderr
    line = one_line(stderr)
    assert re.fullmatch(
        rf"{interrupted}: the match was aborted at \d+:\d\d; recording the abort failed too:"
        r" OSError: \[Errno 28\] No space left on device: '.*'",
        line,
    ), line


# `moba-env` with a SIGTERM sent to itself at a point where the match is over: after
# `FileRecorder.finish` has written it, or as `asyncio.run` closes its loop.
TERM_AT = """
import asyncio, os, signal, sys
from moba_env.llm.record import FileRecorder

def then_term(original):
    def patched(self, *args):
        original(self, *args)
        os.kill(os.getpid(), signal.SIGTERM)
    return patched

if sys.argv[1] == "finish":
    FileRecorder.finish = then_term(FileRecorder.finish)
else:
    asyncio.Runner.close = then_term(asyncio.Runner.close)
from moba_env.__main__ import main
sys.exit(main(sys.argv[2:]))
"""


@pytest.mark.parametrize("at", ["finish", "close"])
@pytest.mark.parametrize("kind", ["bots", "stubs", "llm"])
def test_cli_signal_after_the_match_ended_says_so(
    tmp_path: Path, endpoint: str, kind: str, at: str
) -> None:
    """A SIGTERM that comes once the match is over, even before its adapters close, leaves
    it finished: no traceback, files that say it ended and verify, and a message that
    says so."""
    config = tmp_path / "match.toml"
    blue = {
        "bots": 'kind = "bot"',
        "stubs": "kind = \"stub\"\nresponse = '{}'",
        "llm": f'kind = "llm"\nbase_url = "{endpoint}"\nmodel = "m"',
    }[kind]
    config.write_text(
        f'seed = 1\nmax_game_secs = 8\n[teams.blue]\n{blue}\n[teams.red]\nkind = "bot"\n'
    )
    script = tmp_path / "term_at.py"
    script.write_text(TERM_AT)
    out = tmp_path / "out"
    run = subprocess.run(
        [sys.executable, script, at, "run", config, "--out", out, "--no-preflight"],
        check=False,
        capture_output=True,
        text=True,
        timeout=60,
    )
    assert run.returncode == 143, run.stderr
    assert one_line(run.stderr) == (
        f"interrupted by SIGTERM after the match ended: draw (time cap) at 0:08; {out} holds it"
    )
    assert json.loads((out / "result.json").read_text())["end_reason"] == "time_cap"
    report = verify_replay(out / "replay.jsonl")
    assert report.ok, report.mismatches
