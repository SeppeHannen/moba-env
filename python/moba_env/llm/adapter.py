"""Model adapters: an OpenAI-compatible chat-completions client and a stub for tests.

An adapter turns a list of chat messages into a `Completion`. `complete` never raises for
anything the provider or the network does; the failure comes back in `Completion.error`.
"""

import asyncio
import inspect
import json
import math
import os
import time
from collections.abc import Awaitable, Callable, Mapping, Sequence
from dataclasses import dataclass
from typing import Any, Protocol

import httpx

from moba_env.llm.errors import ConfigError

__all__ = [
    "Adapter",
    "Completion",
    "OpenAICompatibleAdapter",
    "StubAdapter",
    "check_base_url",
    "check_extra",
    "spending_wait",
]

MAX_ERROR_BODY_CHARS = 500
MAX_RETRY_AFTER_S = 60.0

Messages = list[dict[str, str]]


@dataclass
class Completion:
    """One model call's outcome.

    `text` is `None` when there is no answer. `latency_s` is the wall-clock time of the whole
    call, retries and backoff included, and `attempts` counts HTTP attempts. `timed_out` marks
    a call that hit its deadline, which is never retried. `status` is the HTTP status of the
    last response the call got (`None` without one), and `retry_after_header` whether that
    response had a `Retry-After` header. `rate_limited` says whether any attempt got HTTP
    429, or a 402 with a `Retry-After` header, as OpenRouter's in-flight spending budget
    sends while many requests run. `finish_reason` is why the reply ended as the provider
    says it (`"length"` for one cut at the output token cap), and `cached_tokens` the
    prompt tokens it served from its cache (`prompt_tokens_details.cached_tokens`), which
    are among `prompt_tokens`; each is `None` when the provider gives none. `provider` and
    `model` say who served the reply, as the response's top-level `provider` and `model`
    name them (OpenRouter's `provider` is the one it routed the call to); each is `None`
    when the response names none.
    """

    text: str | None
    reasoning: str | None
    latency_s: float
    prompt_tokens: int | None
    completion_tokens: int | None
    reasoning_tokens: int | None
    error: str | None
    timed_out: bool
    attempts: int
    status: int | None = None
    rate_limited: bool = False
    finish_reason: str | None = None
    cached_tokens: int | None = None
    retry_after_header: bool = False
    provider: str | None = None
    model: str | None = None


class Adapter(Protocol):
    async def complete(self, messages: Messages) -> Completion: ...

    async def drop_connections(self) -> None:
        """Closes any connections kept open for later calls, so the next call opens new
        ones; called with none of the adapter's calls running."""
        ...

    async def aclose(self) -> None: ...


class StubAdapter:
    """A scripted adapter: a fixed reply, replies in turn (the last repeats), or a function."""

    def __init__(
        self,
        responses: str | Sequence[str] | Callable[[Messages], str | Awaitable[str]],
    ) -> None:
        if isinstance(responses, str):
            responses = [responses]
        if not callable(responses) and not responses:
            raise ValueError("StubAdapter needs at least one reply")
        self._responses = responses
        self._calls = 0

    async def complete(self, messages: Messages) -> Completion:
        if callable(self._responses):
            reply = self._responses(messages)
            text = await reply if inspect.isawaitable(reply) else reply
        else:
            text = self._responses[min(self._calls, len(self._responses) - 1)]
        self._calls += 1
        return Completion(
            text=text,
            reasoning=None,
            latency_s=0,
            prompt_tokens=None,
            completion_tokens=None,
            reasoning_tokens=None,
            error=None,
            timed_out=False,
            attempts=1,
        )

    async def drop_connections(self) -> None:
        return None

    async def aclose(self) -> None:
        return None


class _Failure(Exception):
    """A response that cannot become a `Completion`; the message goes in `error`."""


class OpenAICompatibleAdapter:
    """Calls `{base_url}/chat/completions` on any OpenAI-compatible server, with plain text out.

    `timeout_s` bounds the whole `complete` call, retries and backoff included. HTTP 429, a
    402 with a `Retry-After` header, 5xx, and connection errors are retried up to `retries`
    times, waiting 1, 2, 4, 8 ... seconds or the `Retry-After` header (at most 60 s); either
    wait is cut to the time left. A timeout is not retried, and a redirect is not followed.
    The adapter owns one `httpx.AsyncClient`, made on first use; call `aclose`.
    """

    def __init__(
        self,
        *,
        base_url: str,
        model: str,
        api_key_env: str | None,
        temperature: float | None = None,
        max_tokens: int | None = None,
        timeout_s: float = 120.0,
        retries: int = 4,
        extra: Mapping[str, object] | None = None,
        transport: httpx.AsyncBaseTransport | None = None,
        sleep: Callable[[float], Awaitable[None]] = asyncio.sleep,
    ) -> None:
        self._api_key: str | None = None
        if api_key_env is not None:
            self._api_key = os.environ.get(api_key_env) or None
            if self._api_key is None:
                raise ConfigError(f'api key env var "{api_key_env}" is not set')
            if not self._api_key.isascii():
                raise ConfigError(f'api key env var "{api_key_env}" holds non-ASCII characters')
        check_base_url(base_url)
        self._extra = dict(extra) if extra else {}
        check_extra(self._extra)
        self._url = base_url.rstrip("/") + "/chat/completions"
        self._model = model
        self._temperature = temperature
        self._max_tokens = max_tokens
        self._timeout_s = timeout_s
        self._retries = retries
        self._transport = transport
        self._sleep = sleep
        self._client: httpx.AsyncClient | None = None

    async def drop_connections(self) -> None:
        """Closes the client and its connection pool; the next call makes a new one."""
        client, self._client = self._client, None
        if client is not None:
            await client.aclose()

    async def aclose(self) -> None:
        await self.drop_connections()

    def _body(self, messages: Messages) -> dict[str, object]:
        body: dict[str, object] = {"model": self._model, "messages": messages}
        if self._temperature is not None:
            body["temperature"] = self._temperature
        if self._max_tokens is not None:
            body["max_tokens"] = self._max_tokens
        body.update(self._extra)
        return body

    def _scrub(self, text: str) -> str:
        if self._api_key:
            text = text.replace(self._api_key, "[redacted]")
        return text

    async def complete(self, messages: Messages) -> Completion:
        start = time.monotonic()
        state = _Run()
        try:
            async with asyncio.timeout(self._timeout_s):
                result = await self._run(messages, state, start + self._timeout_s)
        except TimeoutError:
            error = f"timed out after {self._timeout_s:g} s"
            if state.last_error:
                error += f"; last error: {state.last_error}"
            result = _failed(error, timed_out=True)
        # The last resort: the runner must never crash on a model call.
        except Exception as e:  # noqa: BLE001
            result = _failed(f"{type(e).__name__}: {e}")
        result.error = self._scrub(result.error) if result.error else None
        result.attempts = state.attempts
        result.status = state.status
        result.retry_after_header = state.retry_after_header
        result.rate_limited = state.rate_limited
        result.latency_s = time.monotonic() - start
        return result

    async def _run(self, messages: Messages, state: "_Run", deadline: float) -> Completion:
        if self._client is None:
            self._client = httpx.AsyncClient(transport=self._transport, timeout=None)
        headers = {"Authorization": f"Bearer {self._api_key}"} if self._api_key else {}
        body = self._body(messages)
        for attempt in range(self._retries + 1):
            state.attempts += 1
            retry_after: float | None = None
            try:
                response = await self._client.post(self._url, json=body, headers=headers)
            except httpx.HTTPError as e:
                state.last_error = f"{type(e).__name__}: {e}"
            else:
                status = state.status = response.status_code
                state.retry_after_header = "Retry-After" in response.headers
                limited = status == 429 or spending_wait(status, state.retry_after_header)
                state.rate_limited |= limited
                if limited or status >= 500:
                    state.last_error = _http_error(response, self._api_key)
                    retry_after = _parse_retry_after(response.headers.get("Retry-After"))
                elif status >= 300:
                    return _failed(_http_error(response, self._api_key))
                else:
                    try:
                        return _parse(response, self._api_key)
                    except _Failure as e:
                        return _failed(str(e))
            if attempt == self._retries:
                break
            delay = retry_after if retry_after is not None else float(2**attempt)
            await self._sleep(max(0.0, min(delay, deadline - time.monotonic())))
        attempts = f"{state.attempts} attempt{'' if state.attempts == 1 else 's'}"
        return _failed(f"gave up after {attempts}; last error: {state.last_error}")


@dataclass
class _Run:
    attempts: int = 0
    last_error: str | None = None
    status: int | None = None
    retry_after_header: bool = False
    rate_limited: bool = False


def _failed(error: str, *, timed_out: bool = False) -> Completion:
    return Completion(
        text=None,
        reasoning=None,
        latency_s=0,
        prompt_tokens=None,
        completion_tokens=None,
        reasoning_tokens=None,
        error=error,
        timed_out=timed_out,
        attempts=0,
    )


def _http_error(response: httpx.Response, secret: str | None) -> str:
    """The error of a response with an error status: the status, where a redirect
    points, which is not followed, and the body, if any."""
    error = f"HTTP {response.status_code}"
    if response.is_redirect:
        error += f" to {_quote(response.headers['Location'], secret)}"
    return f"{error}: {_quote(response.text, secret)}" if response.text else error


def _quote(text: str, secret: str | None) -> str:
    """Cut a provider body for an error; scrub first so a key at the cut is not left in part."""
    if secret:
        text = text.replace(secret, "[redacted]")
    return text[:MAX_ERROR_BODY_CHARS]


def spending_wait(status: int | None, retry_after_header: bool) -> bool:
    """Whether a response of HTTP `status`, with a `Retry-After` header or without, is a
    limit on spending that clears, to wait out as a 429 is: a 402 that says when to try
    again, as OpenRouter's in-flight budget does once the requests running at once
    settle. A 402 without the header, as when credits run out, refuses the request. The
    adapter's retries and the round's (`players.refused`) both go by this."""
    return status == 402 and retry_after_header


def check_base_url(base_url: str, path: str = "base_url") -> None:
    """`ConfigError`, its message starting with `path`, unless `base_url` is an http(s)
    URL with a host."""
    try:
        url = httpx.URL(base_url)
    except httpx.InvalidURL as e:
        raise ConfigError(f"{path}: not a valid URL: {e}") from None
    if url.scheme not in ("http", "https") or not url.host:
        raise ConfigError(f"{path}: must be an http(s) URL with a host, got {base_url!r}")


# Why `extra` may not set a key: the adapter sends the model and the messages, and reads
# one JSON response.
_OWNED = {
    "model": "the adapter sets the model itself",
    "messages": "the adapter sets the messages itself",
    "stream": "the adapter reads one JSON response, not a stream",
}


def check_extra(extra: Mapping[str, object], path: str = "extra") -> None:
    """`ConfigError`, its message starting with `path` and the key, for an extra request
    parameter the adapter cannot send: one it sets or reads itself, or a value that is
    not JSON (NaN and infinities included, as httpx refuses them)."""
    for key, value in extra.items():
        if key in _OWNED:
            raise ConfigError(f"{path}.{key}: {_OWNED[key]}")
        try:
            json.dumps({key: value}, allow_nan=False)
        except (TypeError, ValueError):
            raise ConfigError(f"{path}.{key}: is not JSON: {value!r}") from None


def _parse_retry_after(value: str | None) -> float | None:
    """Delta-seconds only; an HTTP-date or junk gives `None` (use the backoff schedule)."""
    if value is None:
        return None
    try:
        seconds = float(value)
    except ValueError:
        return None
    if not math.isfinite(seconds) or seconds < 0:
        return None
    return min(seconds, MAX_RETRY_AFTER_S)


def _int(value: object) -> int | None:
    return value if isinstance(value, int) and not isinstance(value, bool) else None


def _parse(response: httpx.Response, secret: str | None) -> Completion:
    try:
        data: Any = response.json()
    except ValueError:
        raise _Failure(f"response is not JSON: {_quote(response.text, secret)}") from None
    if not isinstance(data, dict):
        raise _Failure(f"response is not a JSON object: {_quote(response.text, secret)}")
    choices = data.get("choices")
    choice = choices[0] if isinstance(choices, list) and choices else None
    finish_reason = choice.get("finish_reason") if isinstance(choice, dict) else None
    finish_reason = finish_reason if isinstance(finish_reason, str) else None
    # OpenRouter reports an error that happens during generation in an HTTP 200 reply,
    # at the top level or on the choice beside the partial content, and ends such a
    # reply with the finish reason "error": the provider failed the call, though the
    # tokens may have been spent.
    error = data.get("error")
    if error is None and isinstance(choice, dict):
        error = choice.get("error")
    text: str | None = None
    reasoning: str | None = None
    if error is not None:
        failure: str | None = f"provider error: {_quote(str(error), secret)}"
    elif finish_reason == "error":
        failure = 'provider error: the reply ended with finish_reason "error"'
    elif choice is None:
        raise _Failure(f"response has no choices: {_quote(response.text, secret)}")
    else:
        failure = None
        text, reasoning = _message(choice, response, secret)

    usage = data.get("usage")
    usage = usage if isinstance(usage, dict) else {}
    details = usage.get("completion_tokens_details")
    details = details if isinstance(details, dict) else {}
    prompt_details = usage.get("prompt_tokens_details")
    prompt_details = prompt_details if isinstance(prompt_details, dict) else {}
    provider, model = data.get("provider"), data.get("model")
    return Completion(
        text=text,
        reasoning=reasoning,
        latency_s=0,
        prompt_tokens=_int(usage.get("prompt_tokens")),
        completion_tokens=_int(usage.get("completion_tokens")),
        reasoning_tokens=_int(details.get("reasoning_tokens")),
        error=failure,
        timed_out=False,
        attempts=0,
        finish_reason=finish_reason,
        cached_tokens=_int(prompt_details.get("cached_tokens")),
        provider=provider if isinstance(provider, str) else None,
        model=model if isinstance(model, str) else None,
    )


def _message(
    choice: Any, response: httpx.Response, secret: str | None
) -> tuple[str | None, str | None]:
    """The text and the reasoning of `choice`, the first of `response`'s; `_Failure` for
    a choice without a message or with content of an unexpected type."""
    message = choice.get("message") if isinstance(choice, dict) else None
    if not isinstance(message, dict):
        raise _Failure(f"choice has no message: {_quote(response.text, secret)}")

    reasoning: str | None = None
    for key in ("reasoning_content", "reasoning"):
        value = message.get(key)
        if isinstance(value, str) and value:
            reasoning = value
            break

    content = message.get("content")
    text: str | None
    if content is None:
        text = "" if reasoning else None
    elif isinstance(content, str):
        text = content
    elif isinstance(content, list):
        text = "".join(
            part["text"]
            for part in content
            if isinstance(part, dict)
            and part.get("type") == "text"
            and isinstance(part.get("text"), str)
        )
    else:
        raise _Failure(f"message content has unexpected type {type(content).__name__}")
    return text, reasoning
