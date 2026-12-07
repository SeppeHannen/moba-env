"""The adapters that play a match's seats, made from its config."""

import asyncio

from moba_env.llm.adapter import Adapter, OpenAICompatibleAdapter, StubAdapter
from moba_env.llm.config import parse_config
from moba_env.llm.players import closing, make_players


def test_seats_with_the_same_settings_share_one_adapter() -> None:
    config = parse_config("""
        seed = 1
        [teams.blue]
        kind = "llm"
        base_url = "http://127.0.0.1:9/v1"
        model = "m"
        [teams.blue.roles.support]
        max_tokens = 50
        [teams.red]
        kind = "stub"
        response = "{}"
        [teams.red.roles.jungle]
        kind = "bot"
    """)
    given = StubAdapter("{}")
    built: list[Adapter] = []
    players = make_players(config, {9: given}, built)

    async def close() -> None:
        async with closing(built):
            pass

    asyncio.run(close())
    assert sorted(players) == [0, 1, 2, 3, 4, 5, 7, 8, 9]
    assert all(players[n] is players[0] for n in range(4))
    assert isinstance(players[0], OpenAICompatibleAdapter) and players[4] is not players[0]
    assert all(isinstance(players[n], StubAdapter) for n in (5, 7, 8))
    assert players[9] is given and given not in built
    assert len(built) == 5 and len(set(map(id, built))) == 5
