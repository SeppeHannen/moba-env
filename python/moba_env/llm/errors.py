"""Errors a match raises: those of its setup, before any game is played, and the one
that aborts a match its endpoints cannot play."""

__all__ = ["ConfigError", "EndpointError", "PreflightError"]


class ConfigError(Exception):
    """A match or model configuration is unusable (for example, a missing API key variable)."""


class PreflightError(Exception):
    """A model failed the preflight check, so the match must not start."""


class EndpointError(Exception):
    """Model calls of a round failed in a way no decision can come of, so the match was
    aborted: one was refused for its request, or they kept failing for their provider
    past the outage budget. The message names the seats, each endpoint (its model and
    base URL), and the error with its HTTP status."""
