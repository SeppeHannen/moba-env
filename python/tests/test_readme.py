"""The README's code cannot rot: every fenced block names one of `LANGUAGES` (rustdoc
runs an unnamed one as Rust, and `cargo test` runs the Rust ones), and every Python
block runs.

A Python block that needs a network or credentials starts with a line beginning with
`# Not run by the README test:`, followed by why; it is reported as skipped, never
passed over silently.
"""

import re
from pathlib import Path

import pytest

README = Path(__file__).resolve().parents[2] / "README.md"
SKIP = "# Not run by the README test:"
# What a block may be: Python, run here; Rust, which `cargo test` runs as a doctest; or
# shown and not run. Any other name, such as `py` or `rust,no_run`, would leave a block
# that looks tested but is not.
LANGUAGES = {"console", "python", "rust", "sh", "text", "toml"}
FENCE = re.compile(r"^ *```(.*)$")


def fenced_blocks(text: str) -> list[tuple[int, str, str]]:
    """Each fenced block in the Markdown `text`: the line its fence opens on (from 1), its
    language, and its code."""
    blocks = []
    lines = text.splitlines()
    i = 0
    while i < len(lines):
        if m := FENCE.match(lines[i]):
            start, language = i, m[1].strip()
            i += 1
            while i < len(lines) and not FENCE.match(lines[i]):
                i += 1
            assert i < len(lines), f"the block at line {start + 1} is not closed"
            blocks.append((start + 1, language, "\n".join(lines[start + 1 : i]) + "\n"))
        i += 1
    return blocks


BLOCKS = fenced_blocks(README.read_text(encoding="utf-8"))
PYTHON = [(line, code) for line, language, code in BLOCKS if language == "python"]


def test_fenced_blocks_are_read_with_their_lines() -> None:
    text = "# t\n\n```sh\nls\n```\n\n  ```python\n  x = 1\n  ```\n```\nfn main() {}\n```\n"
    assert fenced_blocks(text) == [
        (3, "sh", "ls\n"),
        (7, "python", "  x = 1\n"),
        (10, "", "fn main() {}\n"),
    ]


def test_every_fenced_block_names_a_language_it_is_run_or_shown_as() -> None:
    unknown = [(line, language) for line, language, _ in BLOCKS if language not in LANGUAGES]
    assert unknown == [], f"README.md blocks named none of {sorted(LANGUAGES)}, by line: {unknown}"


def test_readme_has_python_and_rust_blocks() -> None:
    languages = [language for _, language, _ in BLOCKS]
    assert "python" in languages
    assert "rust" in languages


@pytest.mark.parametrize(("line", "code"), PYTHON, ids=[f"line {line}" for line, _ in PYTHON])
def test_python_block_runs(
    line: int, code: str, tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    """Each block runs on its own, in an empty directory, as a script would."""
    first = code.splitlines()[0]
    if first.startswith(SKIP):
        pytest.skip(first.removeprefix(SKIP).strip())
    monkeypatch.chdir(tmp_path)
    code_object = compile(code, f"README.md, block at line {line}", "exec")
    # Running the README's code is the point.
    exec(code_object, {"__name__": "__main__"})  # noqa: S102
