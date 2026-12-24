"""Export one local replay. Run with python -m replay from the moba-env root."""

import argparse
from dataclasses import dataclass
from pathlib import Path

from .adapter import MobaReplay
from .export import encode, render


@dataclass(frozen=True)
class ExportOptions:
    recording: Path
    output: Path
    renderer: Path


def report_progress(count: int) -> None:
    """Report each completed group of 5,000 frames."""
    if count % 5000 == 0:
        print(f"Encoded {count} frames", flush=True)


def read_options(parser: argparse.ArgumentParser) -> ExportOptions:
    """Require a recording, HTML destination and a matching engine renderer."""
    parser.add_argument("replay", type=Path)
    parser.add_argument("-o", "--output", type=Path)
    parser.add_argument(
        "--moba", type=Path, default=Path(__file__).resolve().parents[1] / "target/release/moba"
    )
    arguments = parser.parse_args()
    recording: Path = arguments.replay
    output: Path = recording.with_suffix(".html") if arguments.output is None else arguments.output
    renderer: Path = arguments.moba
    if not recording.is_file():
        parser.error(f"Expected a recording file at {recording}")
    if recording.resolve() == output.resolve():
        parser.error("Expected an output path distinct from the recording")
    if output.suffix.lower() != ".html":
        parser.error("Choose an .html output file")
    if not renderer.is_file():
        parser.error("Build the map renderer with cargo build --locked --release -p moba-cli")
    return ExportOptions(recording, output, renderer.resolve())


def main() -> None:
    """Export a completed match into a single local HTML file."""
    parser = argparse.ArgumentParser(description=__doc__)
    options = read_options(parser)
    try:
        source = MobaReplay(options.recording, options.renderer)
        render(encode(source, progress=report_progress), options.output)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    print(f"Open {options.output.resolve().as_uri()}")


if __name__ == "__main__":
    main()
