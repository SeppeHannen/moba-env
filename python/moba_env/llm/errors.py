"""Errors the match setup raises before any game is played."""

__all__ = ["ConfigError", "PreflightError"]


class ConfigError(Exception):
    """A match or model configuration is unusable (for example, a missing API key variable)."""


class PreflightError(Exception):
    """A model failed the preflight check, so the match must not start."""
