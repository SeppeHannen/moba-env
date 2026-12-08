"""moba-env: a deterministic 5v5 MOBA engine for agents and language models."""

from moba_env._core import Engine, __version__, bot_match_hash
from moba_env.env import MobaEnv

__all__ = ["HARNESS_VERSION", "Engine", "MobaEnv", "__version__", "bot_match_hash"]

# The version of the language-model harness (`moba_env.llm`), which the replay header
# and `result.json` record. Bump it with every change to the parser, the prompts, or the
# runner that alters what a transcript's reply reads again as: `verify` reads again
# only the replies of transcripts recorded under this version.
HARNESS_VERSION = 1
