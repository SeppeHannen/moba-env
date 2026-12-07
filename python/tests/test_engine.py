"""The engine binding."""

from importlib.metadata import version

import moba_env


def test_version_is_crate_version() -> None:
    assert moba_env.__version__ == version("moba-env")
