"""The model adapters: the OpenAI-compatible client (through `httpx.MockTransport`) and the stub."""

import asyncio
import json
from collections.abc import Callable
from typing import Any

import httpx
import pytest

from moba_env.llm.adapter import Completion, OpenAICompatibleAdapter, StubAdapter, spending_wait
from moba_env.llm.errors import ConfigError

MESSAGES = [{"role": "system", "content": "sys"}, {"role": "user", "content": "hi"}]
KEY_VAR = "MOBA_TEST_API_KEY"
SECRET = "sk-super-secret-value"


class Sleeps:
    """An instant `sleep` that records the delays it was asked for."""

    def __init__(self) -> None:
        self.delays: list[float] = []

    async def __call__(self, delay: float) -> None:
        self.delays.append(delay)


class ClosingTransport(httpx.MockTransport):
    closed = False

    async def aclose(self) -> None:
        self.closed = True
        await super().aclose()


def ok_body(content: Any = "hello", **message: Any) -> dict[str, Any]:
    return {"choices": [{"message": {"content": content, **message}}]}


def adapter(
    handler: Callable[[httpx.Request], Any],
    sleeps: Sleeps | None = None,
    **kwargs: Any,
) -> OpenAICompatibleAdapter:
    kwargs.setdefault("api_key_env", None)
    return OpenAICompatibleAdapter(
        base_url="https://api.example/v1",
        model="m",
        transport=httpx.MockTransport(handler),
        sleep=sleeps if sleeps is not None else Sleeps(),
        **kwargs,
    )


def run(a: OpenAICompatibleAdapter) -> Completion:
    async def go() -> Completion:
        try:
            return await a.complete(MESSAGES)
        finally:
            await a.aclose()

    return asyncio.run(go())


def test_success_parses_text_usage_latency() -> None:
    body = ok_body(
        "answer",
        reasoning_content="thinking",
    )
    body["usage"] = {
        "prompt_tokens": 11,
        "completion_tokens": 22,
        "completion_tokens_details": {"reasoning_tokens": 5},
    }
    seen: list[httpx.Request] = []

    def handler(request: httpx.Request) -> httpx.Response:
        seen.append(request)
        return httpx.Response(200, json=body)

    c = run(adapter(handler, temperature=0.5, max_tokens=64))
    assert c.text == "answer"
    assert c.reasoning == "thinking"
    assert (c.prompt_tokens, c.completion_tokens, c.reasoning_tokens) == (11, 22, 5)
    assert c.error is None and not c.timed_out
    assert c.attempts == 1
    assert c.latency_s >= 0
    assert str(seen[0].url) == "https://api.example/v1/chat/completions"
    sent = json.loads(seen[0].content)
    assert sent == {"model": "m", "messages": MESSAGES, "temperature": 0.5, "max_tokens": 64}


@pytest.mark.parametrize(
    ("extra", "finish_reason", "cached_tokens"),
    [
        ({"finish_reason": "length"}, "length", 1500),
        ({"finish_reason": "stop"}, "stop", 1500),
        ({}, None, 1500),
    ],
    ids=["length", "stop", "none"],
)
def test_the_finish_reason_and_cached_prompt_tokens_are_read(
    extra: dict[str, Any], finish_reason: str | None, cached_tokens: int
) -> None:
    """Why the reply ended, so a reply cut at the output cap is told apart, and the
    prompt tokens the provider served from its cache, which most price lower."""
    body = {"choices": [{"message": {"content": "x"}, **extra}]}
    body["usage"] = {
        "prompt_tokens": 2000,
        "completion_tokens": 10,
        "prompt_tokens_details": {"cached_tokens": cached_tokens},
    }
    c = run(adapter(lambda r: httpx.Response(200, json=body)))
    assert (c.finish_reason, c.cached_tokens, c.prompt_tokens) == (
        finish_reason,
        cached_tokens,
        2000,
    )


@pytest.mark.parametrize(
    "usage", [{}, {"prompt_tokens_details": None}, {"prompt_tokens_details": {"cached": 3}}]
)
def test_no_cached_tokens_without_them_in_the_usage(usage: dict[str, Any]) -> None:
    body = {**ok_body(), "usage": usage}
    c = run(adapter(lambda r: httpx.Response(200, json=body)))
    assert c.cached_tokens is None


def test_reasoning_field_fallback() -> None:
    c = run(adapter(lambda r: httpx.Response(200, json=ok_body("x", reasoning="why"))))
    assert c.reasoning == "why"


@pytest.mark.parametrize(
    ("respond", "status", "rate_limited"),
    [
        (lambda n: httpx.Response(200, json=ok_body()), 200, False),
        (lambda n: httpx.Response(402, text="no credits"), 402, False),
        (lambda n: httpx.Response(200, text="not json"), 200, False),
        (lambda n: httpx.Response(503 if n == 1 else 429), 429, True),
        (lambda n: httpx.Response(429) if n == 1 else httpx.Response(500), 500, True),
        (lambda n: (_ for _ in ()).throw(httpx.ConnectError("refused")), None, False),
    ],
    ids=["ok", "402", "bad 200", "503 then 429", "429 then 500", "no connection"],
)
def test_a_call_says_the_status_it_ended_on_and_whether_it_was_rate_limited(
    respond: Callable[[int], httpx.Response], status: int | None, rate_limited: bool
) -> None:
    """What the runner tells a refused call apart by, and a timeout spent waiting on a
    rate limit."""
    calls: list[int] = []

    def handler(request: httpx.Request) -> httpx.Response:
        calls.append(1)
        return respond(len(calls))

    c = run(adapter(handler, retries=1))
    assert (c.status, c.rate_limited) == (status, rate_limited)


@pytest.mark.parametrize("status", [301, 302, 307, 308])
def test_a_redirect_is_not_followed_and_says_where_it_points(status: int) -> None:
    """A 3xx says the base URL is wrong, as http for https: it is neither followed nor
    retried, and the error names where the endpoint points."""
    calls: list[int] = []
    location = "https://api.example/v1/chat/completions"

    def handler(request: httpx.Request) -> httpx.Response:
        calls.append(1)
        return httpx.Response(status, headers={"Location": location}, text="moved")

    c = run(adapter(handler, retries=3))
    assert (c.status, c.error, len(calls)) == (status, f"HTTP {status} to {location}: moved", 1)


@pytest.mark.parametrize(
    ("status", "retry_after_header", "waits"),
    [
        (402, True, True),
        (402, False, False),
        (401, True, False),
        (429, True, False),
        (None, True, False),
    ],
)
def test_only_a_402_that_says_when_to_try_again_is_a_spending_wait(
    status: int | None, retry_after_header: bool, waits: bool
) -> None:
    """The one rule both the adapter's retries and the round's go by; a 429 is a wait
    of its own, with the header or without."""
    assert spending_wait(status, retry_after_header) is waits


def test_retries_429_then_succeeds() -> None:
    calls = []

    def handler(request: httpx.Request) -> httpx.Response:
        calls.append(1)
        if len(calls) < 3:
            return httpx.Response(429)
        return httpx.Response(200, json=ok_body())

    sleeps = Sleeps()
    c = run(adapter(handler, sleeps))
    assert c.text == "hello" and c.error is None
    assert c.attempts == 3
    assert sleeps.delays == [1, 2]


def test_retries_5xx_and_connection_errors() -> None:
    calls = []

    def handler(request: httpx.Request) -> httpx.Response:
        calls.append(1)
        if len(calls) == 1:
            raise httpx.ConnectError("refused")
        if len(calls) == 2:
            return httpx.Response(503)
        return httpx.Response(200, json=ok_body())

    c = run(adapter(handler))
    assert c.text == "hello" and c.attempts == 3


def test_honors_retry_after() -> None:
    calls = []

    def handler(request: httpx.Request) -> httpx.Response:
        calls.append(1)
        if len(calls) == 1:
            return httpx.Response(429, headers={"Retry-After": "7"})
        if len(calls) == 2:
            return httpx.Response(429, headers={"Retry-After": "9999"})
        return httpx.Response(200, json=ok_body())

    sleeps = Sleeps()
    run(adapter(handler, sleeps, timeout_s=1000))
    assert sleeps.delays == [7, 60]


def test_retry_after_http_date_falls_back_to_backoff() -> None:
    calls = []

    def handler(request: httpx.Request) -> httpx.Response:
        calls.append(1)
        if len(calls) == 1:
            return httpx.Response(429, headers={"Retry-After": "Wed, 21 Oct 2026 07:28:00 GMT"})
        return httpx.Response(200, json=ok_body())

    sleeps = Sleeps()
    run(adapter(handler, sleeps))
    assert sleeps.delays == [1]


def test_gives_up_after_retries() -> None:
    sleeps = Sleeps()
    c = run(adapter(lambda r: httpx.Response(500, text="boom"), sleeps, retries=4))
    assert c.text is None
    assert c.attempts == 5
    assert c.error is not None and "500" in c.error
    assert not c.timed_out
    assert sleeps.delays == [1, 2, 4, 8]


@pytest.mark.parametrize(("retries", "attempts"), [(0, "1 attempt"), (1, "2 attempts")])
def test_giving_up_counts_one_attempt_in_the_singular(retries: int, attempts: str) -> None:
    c = run(adapter(lambda r: httpx.Response(503), retries=retries))
    assert c.error == f"gave up after {attempts}; last error: HTTP 503"


def test_the_last_error_of_a_call_given_up_quotes_its_body_and_never_the_key(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    """An outage that outlasts the retries ends a match, so what the provider said of it
    is kept."""
    monkeypatch.setenv(KEY_VAR, SECRET)
    reply = httpx.Response(503, text=f"overloaded, key {SECRET}")
    c = run(adapter(lambda r: reply, retries=0, api_key_env=KEY_VAR))
    assert c.error == "gave up after 1 attempt; last error: HTTP 503: overloaded, key [redacted]"


def test_other_4xx_is_not_retried_and_quotes_capped_body() -> None:
    sleeps = Sleeps()
    c = run(adapter(lambda r: httpx.Response(400, text="x" * 2000), sleeps))
    assert c.attempts == 1 and sleeps.delays == []
    assert c.error is not None and "400" in c.error
    assert len(c.error) < 700


def test_timeout_is_reported_not_raised() -> None:
    async def go() -> Completion:
        never = asyncio.Event()

        async def handler(request: httpx.Request) -> httpx.Response:
            await never.wait()
            return httpx.Response(200, json=ok_body())

        a = adapter(handler, timeout_s=0.05)
        try:
            return await a.complete(MESSAGES)
        finally:
            await a.aclose()

    c = asyncio.run(go())
    assert c.timed_out is True
    assert c.text is None
    assert c.error is not None and "timed out" in c.error
    assert c.attempts == 1
    assert c.latency_s >= 0.05


def test_a_timeout_after_a_429_on_any_attempt_is_rate_limited() -> None:
    """A 429, then a reply slower than what is left of the deadline: the call timed out
    while its model was answering, yet it is rate limited, as `rate_limited_timeouts`
    counts the timeouts of calls that got a 429 on any attempt."""

    async def go() -> Completion:
        never = asyncio.Event()
        calls: list[int] = []

        async def handler(request: httpx.Request) -> httpx.Response:
            calls.append(1)
            if len(calls) == 1:
                return httpx.Response(429)
            await never.wait()
            return httpx.Response(200, json=ok_body())

        a = adapter(handler, timeout_s=0.05)
        try:
            return await a.complete(MESSAGES)
        finally:
            await a.aclose()

    c = asyncio.run(go())
    assert (c.timed_out, c.rate_limited, c.attempts) == (True, True, 2)


def test_timeout_bounds_retries_and_sleeps_together() -> None:
    async def go() -> tuple[Completion, list[float]]:
        delays: list[float] = []

        async def real_sleep(delay: float) -> None:
            delays.append(delay)
            await asyncio.sleep(delay)

        a = adapter(lambda r: httpx.Response(429), None, timeout_s=0.1)
        a._sleep = real_sleep
        try:
            return await a.complete(MESSAGES), delays
        finally:
            await a.aclose()

    c, delays = asyncio.run(go())
    assert c.timed_out is True
    assert c.error is not None and "last error: HTTP 429" in c.error
    assert c.attempts == 1
    assert delays and max(delays) <= 0.1
    assert c.latency_s < 1


def test_http_200_error_body_is_error() -> None:
    c = run(adapter(lambda r: httpx.Response(200, json={"error": {"message": "overloaded"}})))
    assert c.text is None and c.error is not None and "overloaded" in c.error
    assert c.attempts == 1


# The usage OpenRouter sends with every reply, as its API reference documents it
# (https://openrouter.ai/docs/api_reference/overview, `ResponseUsage`).
OPENROUTER_USAGE = {
    "prompt_tokens": 6012,
    "completion_tokens": 1840,
    "total_tokens": 7852,
    "prompt_tokens_details": {"cached_tokens": 4096},
    "completion_tokens_details": {"reasoning_tokens": 1700},
    "cost": 0.0151,
    "is_byok": False,
}


def test_an_openrouter_reply_gives_its_text_reasoning_usage_and_finish_reason() -> None:
    """A reply in the shape OpenRouter documents for chat completions: the reasoning
    in `message.reasoning` beside its structured `reasoning_details`, the normalized
    `finish_reason` beside the provider's own, the usage with the cached prompt tokens
    and the reasoning tokens, and who served it, the provider OpenRouter routed the call
    to and the model."""
    body = {
        "id": "gen-1795430642-6gWd5yqNOcR4rpmZj49T",
        "object": "chat.completion",
        "created": 1795430642,
        "model": "thinkingmachines/inkling",
        "provider": "Together",
        "system_fingerprint": None,
        "choices": [
            {
                "index": 0,
                "logprobs": None,
                "finish_reason": "stop",
                "native_finish_reason": "stop",
                "message": {
                    "role": "assistant",
                    "content": '{"standing_order": {"type": "push", "lane": "mid"}}',
                    "refusal": None,
                    "reasoning": "The wave is pushing; hold mid.",
                    "reasoning_details": [
                        {
                            "type": "reasoning.text",
                            "text": "The wave is pushing; hold mid.",
                            "format": "unknown",
                            "index": 0,
                        }
                    ],
                },
            }
        ],
        "usage": OPENROUTER_USAGE,
    }
    c = run(adapter(lambda r: httpx.Response(200, json=body)))
    assert c.error is None
    assert c.text == '{"standing_order": {"type": "push", "lane": "mid"}}'
    assert c.reasoning == "The wave is pushing; hold mid."
    assert c.finish_reason == "stop"
    assert (c.provider, c.model) == ("Together", "thinkingmachines/inkling")
    assert (c.prompt_tokens, c.cached_tokens, c.completion_tokens, c.reasoning_tokens) == (
        6012,
        4096,
        1840,
        1700,
    )


def test_an_error_openrouter_puts_on_the_choice_is_the_providers_and_keeps_its_tokens() -> None:
    """OpenRouter reports an error that happens during generation in an HTTP 200 reply,
    either at the top level or on the choice beside the partial content
    (https://openrouter.ai/docs/api_reference/errors-and-debugging).
    The partial content is no reply of the model's, so the call failed, but its tokens
    were spent and count, and who served it is kept."""
    body = {
        "id": "gen-1795430642-6gWd5yqNOcR4rpmZj49T",
        "object": "chat.completion",
        "created": 1795430642,
        "model": "thinkingmachines/inkling",
        "provider": "Together",
        "choices": [
            {
                "index": 0,
                "finish_reason": "error",
                "native_finish_reason": "error",
                "message": {"role": "assistant", "content": '{"standing_order": {"ty'},
                "error": {
                    "code": 502,
                    "message": "Provider returned error",
                    "metadata": {"provider_name": "Together", "raw": "connection reset"},
                },
            }
        ],
        "usage": OPENROUTER_USAGE,
    }
    c = run(adapter(lambda r: httpx.Response(200, json=body)))
    assert c.text is None and c.reasoning is None
    assert c.error is not None and c.error.startswith("provider error: ")
    assert "Provider returned error" in c.error and "connection reset" in c.error
    assert not c.timed_out and (c.status, c.attempts) == (200, 1)
    assert c.finish_reason == "error"
    assert (c.provider, c.model) == ("Together", "thinkingmachines/inkling")
    assert (c.prompt_tokens, c.cached_tokens, c.completion_tokens, c.reasoning_tokens) == (
        6012,
        4096,
        1840,
        1700,
    )


def tokens(c: Completion) -> tuple[int | None, ...]:
    return (c.prompt_tokens, c.cached_tokens, c.completion_tokens, c.reasoning_tokens)


def test_an_error_openrouter_puts_at_the_top_level_keeps_who_served_it_and_its_tokens() -> None:
    """The other form OpenRouter gives an error during generation in an HTTP 200 reply,
    at the top level, is read as the one on the choice is: the provider's failure, with
    who served it and the tokens it spent."""
    body = {
        "id": "gen-1795430642-6gWd5yqNOcR4rpmZj49T",
        "object": "chat.completion",
        "created": 1795430642,
        "model": "thinkingmachines/inkling",
        "provider": "Modal",
        "error": {
            "code": 502,
            "message": "Provider returned error",
            "metadata": {"provider_name": "Modal", "raw": "upstream timeout"},
        },
        "usage": OPENROUTER_USAGE,
    }
    c = run(adapter(lambda r: httpx.Response(200, json=body)))
    assert c.text is None and c.reasoning is None and not c.timed_out
    assert c.error is not None and c.error.startswith("provider error: ")
    assert "Provider returned error" in c.error and "upstream timeout" in c.error
    assert (c.provider, c.model) == ("Modal", "thinkingmachines/inkling")
    assert tokens(c) == (6012, 4096, 1840, 1700)
    assert (c.status, c.attempts, c.finish_reason) == (200, 1, None)


def test_a_reply_that_ended_in_an_error_is_the_providers_failure() -> None:
    """OpenRouter's normalized finish reason `"error"` says generation failed partway,
    with or without an error object beside it: the partial content is no reply of the
    model's."""
    body = {
        "id": "gen-1795430642-6gWd5yqNOcR4rpmZj49T",
        "object": "chat.completion",
        "model": "thinkingmachines/inkling",
        "provider": "Together",
        "choices": [
            {
                "index": 0,
                "finish_reason": "error",
                "native_finish_reason": "error",
                "message": {"role": "assistant", "content": '{"standing_order": {"ty'},
            }
        ],
        "usage": OPENROUTER_USAGE,
    }
    c = run(adapter(lambda r: httpx.Response(200, json=body)))
    assert c.text is None and c.reasoning is None
    assert c.error == 'provider error: the reply ended with finish_reason "error"'
    assert (c.finish_reason, c.provider, c.model) == (
        "error",
        "Together",
        "thinkingmachines/inkling",
    )
    assert tokens(c) == (6012, 4096, 1840, 1700)


@pytest.mark.parametrize(
    "served",
    [{}, {"provider": None, "model": None}, {"provider": 7, "model": ["m"]}],
    ids=["absent", "null", "not text"],
)
def test_who_served_a_reply_is_none_when_the_response_does_not_say(
    served: dict[str, Any],
) -> None:
    c = run(adapter(lambda r: httpx.Response(200, json={**ok_body(), **served})))
    assert c.text == "hello" and (c.provider, c.model) == (None, None)


@pytest.mark.parametrize(
    "response",
    [
        httpx.Response(200, json={"choices": []}),
        httpx.Response(200, json={}),
        httpx.Response(200, json=["not", "an", "object"]),
        httpx.Response(200, text="<html>not json</html>"),
        httpx.Response(200, json={"choices": [{}]}),
        httpx.Response(200, json={"choices": ["x"]}),
        httpx.Response(200, json={"choices": [{"message": {"content": 7}}]}),
    ],
)
def test_malformed_200_is_error(response: httpx.Response) -> None:
    c = run(adapter(lambda r: response))
    assert c.text is None and c.error


def test_no_choices_is_error() -> None:
    c = run(adapter(lambda r: httpx.Response(200, json={"id": "x"})))
    assert c.text is None and c.error is not None and "choices" in c.error


def test_null_content_with_reasoning_is_empty_text() -> None:
    c = run(adapter(lambda r: httpx.Response(200, json=ok_body(None, reasoning_content="r"))))
    assert c.text == "" and c.reasoning == "r" and c.error is None
    c = run(adapter(lambda r: httpx.Response(200, json=ok_body(None))))
    assert c.text is None and c.error is None


def test_content_parts_joined() -> None:
    parts = [
        {"type": "text", "text": "a"},
        {"type": "image_url", "image_url": {"url": "u"}},
        {"type": "text", "text": "b"},
    ]
    c = run(adapter(lambda r: httpx.Response(200, json=ok_body(parts))))
    assert c.text == "ab"


def test_extra_merged_last() -> None:
    seen: list[dict[str, Any]] = []

    def handler(request: httpx.Request) -> httpx.Response:
        seen.append(json.loads(request.content))
        return httpx.Response(200, json=ok_body())

    run(adapter(handler, temperature=0.1, extra={"temperature": 0.9, "top_p": 0.5}))
    assert seen[0]["temperature"] == 0.9 and seen[0]["top_p"] == 0.5


def test_bearer_header_sent(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv(KEY_VAR, SECRET)
    seen: list[httpx.Request] = []

    def handler(request: httpx.Request) -> httpx.Response:
        seen.append(request)
        return httpx.Response(200, json=ok_body())

    run(adapter(handler, api_key_env=KEY_VAR))
    assert seen[0].headers["authorization"] == f"Bearer {SECRET}"


def test_no_authorization_header_without_key_env() -> None:
    seen: list[httpx.Request] = []

    def handler(request: httpx.Request) -> httpx.Response:
        seen.append(request)
        return httpx.Response(200, json=ok_body())

    run(adapter(handler))
    assert "authorization" not in seen[0].headers


def test_missing_api_key_env_raises_config_error(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.delenv(KEY_VAR, raising=False)
    with pytest.raises(ConfigError, match=KEY_VAR):
        adapter(lambda r: httpx.Response(200), api_key_env=KEY_VAR)


def test_empty_api_key_env_raises_config_error(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv(KEY_VAR, "")
    with pytest.raises(ConfigError, match=KEY_VAR):
        adapter(lambda r: httpx.Response(200), api_key_env=KEY_VAR)


def test_api_key_never_appears_in_errors(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv(KEY_VAR, SECRET)
    handlers: list[Callable[[httpx.Request], Any]] = [
        lambda r: httpx.Response(401, text=f"bad key {SECRET}"),
        lambda r: httpx.Response(500, text=f"echo {SECRET}"),
        lambda r: httpx.Response(200, json={"error": f"nope {SECRET}"}),
        lambda r: (_ for _ in ()).throw(httpx.ConnectError(f"connect {SECRET}")),
    ]
    for handler in handlers:
        c = run(adapter(handler, api_key_env=KEY_VAR))
        assert c.error and SECRET not in c.error


def test_aclose_closes_the_shared_client() -> None:
    transport = ClosingTransport(lambda r: httpx.Response(200, json=ok_body()))
    a = OpenAICompatibleAdapter(
        base_url="https://api.example/v1",
        model="m",
        api_key_env=None,
        transport=transport,
        sleep=Sleeps(),
    )

    async def go() -> list[Completion]:
        results = await asyncio.gather(*(a.complete(MESSAGES) for _ in range(5)))
        assert not transport.closed
        await a.aclose()
        return list(results)

    results = asyncio.run(go())
    assert all(c.text == "hello" for c in results)
    assert transport.closed


def test_stub_cycles_and_repeats_last() -> None:
    async def go() -> list[str | None]:
        stub = StubAdapter(["a", "b"])
        return [(await stub.complete(MESSAGES)).text for _ in range(4)]

    assert asyncio.run(go()) == ["a", "b", "b", "b"]


def test_stub_fixed_and_callables() -> None:
    async def go() -> list[Completion]:
        async def async_fn(messages: list[dict[str, str]]) -> str:
            return "async " + messages[-1]["content"]

        return [
            await StubAdapter("fixed").complete(MESSAGES),
            await StubAdapter(lambda m: "sync " + m[-1]["content"]).complete(MESSAGES),
            await StubAdapter(async_fn).complete(MESSAGES),
        ]

    fixed, sync, asynced = asyncio.run(go())
    assert (fixed.text, sync.text, asynced.text) == ("fixed", "sync hi", "async hi")
    assert fixed == Completion(
        text="fixed",
        reasoning=None,
        latency_s=0,
        prompt_tokens=None,
        completion_tokens=None,
        reasoning_tokens=None,
        error=None,
        timed_out=False,
        attempts=1,
    )
    asyncio.run(StubAdapter("x").aclose())


def test_non_text_parts_with_a_text_key_are_skipped() -> None:
    parts = [
        {"type": "reasoning", "text": "secret thoughts"},
        {"type": "text", "text": "a"},
        {"type": "refusal", "text": "no"},
        {"text": "untyped"},
    ]
    c = run(adapter(lambda r: httpx.Response(200, json=ok_body(parts))))
    assert c.text == "a"


def _make(**kwargs: Any) -> OpenAICompatibleAdapter:
    kwargs.setdefault("base_url", "https://api.example/v1")
    return OpenAICompatibleAdapter(model="m", api_key_env=kwargs.pop("api_key_env", None), **kwargs)


def test_config_errors_for_inputs_that_would_raise_later(monkeypatch: pytest.MonkeyPatch) -> None:
    with pytest.raises(ConfigError, match="bad"):
        _make(extra={"bad": object()})
    # httpx refuses NaN in a JSON body.
    with pytest.raises(ConfigError, match=r"^extra\.top_p: is not JSON"):
        _make(extra={"top_p": float("nan")})
    for base_url in ["not a url", "ftp://host/v1", "http://"]:
        with pytest.raises(ConfigError, match="base_url"):
            _make(base_url=base_url)
    monkeypatch.setenv(KEY_VAR, "kéy-secret")
    with pytest.raises(ConfigError, match=KEY_VAR) as info:
        _make(api_key_env=KEY_VAR)
    assert "kéy" not in str(info.value)


@pytest.mark.parametrize("key", ["model", "messages", "stream"])
def test_extra_cannot_set_what_the_adapter_owns(key: str) -> None:
    """The adapter sends the model and the messages, and reads one JSON response."""
    with pytest.raises(ConfigError, match=rf"^extra\.{key}: the adapter "):
        _make(extra={key: True})


def test_unexpected_exception_becomes_error_and_scrubs_key(
    monkeypatch: pytest.MonkeyPatch,
) -> None:
    monkeypatch.setenv(KEY_VAR, SECRET)

    def handler(request: httpx.Request) -> httpx.Response:
        raise RuntimeError(f"weird {SECRET}")

    c = run(adapter(handler, api_key_env=KEY_VAR))
    assert c.error is not None and "RuntimeError" in c.error and SECRET not in c.error


def test_key_straddling_the_body_cut_is_scrubbed(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv(KEY_VAR, SECRET)
    body = "x" * 490 + SECRET + "y" * 100
    for status in (400, 200):
        c = run(adapter(lambda r, s=status: httpx.Response(s, text=body), api_key_env=KEY_VAR))
        assert c.error
        for i in range(len(SECRET) - 7):
            assert SECRET[i : i + 8] not in c.error
