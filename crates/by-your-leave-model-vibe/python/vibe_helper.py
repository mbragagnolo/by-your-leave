"""byleave-model-vibe's embedded one-shot helper (#122, part 4 of #117).

Started fresh by the Rust adapter for each `AdapterCall`, as
``python vibe_helper.py --model <m> --max-tokens <n> [--timeout-s <s>]
[--base-url <url>]``. It reads exactly one inner call line on stdin and
writes exactly one reply line on stdout, then exits 0:

- call line: ``{"system": <str>, "messages": [{"role": "user"|"assistant",
  "content": <str>}]}`` — no tools, no response_format, no output_schema.
- success reply: ``{"text": <str>, "finish_reason":
  "stop"|"length"|"content_filter", "usage": {"input_tokens": n,
  "output_tokens": n, "total_tokens": n, "cache_read_tokens": n,
  "cache_write_tokens": n, "reasoning_tokens": n}}``.
- error reply: ``{"error": {"http_status": n|null, "provider_error":
  s|null, "message": s}}``; the Rust adapter owns the kind mapping.

The completion itself is Vibe's embeddable harness
``execute_utility_completion`` with ``backend="generic"`` and
``api_style="openai"`` passed EXPLICITLY (the #120 spike relied on the
default; production must not repeat the omission) and re-verified against
the pinned harness signature at runtime. One utility completion is
stateless: no session, resume, agent loop, prompt cache, tools, plugins,
skills, hooks, MCP, connectors or subagents; retry is zero; no inner
``SharedCompletionBudget`` (``completion_budget=None``); the required
``max_tokens`` is only an output cap.

The dedicated credential arrives as ``BYLEAVE_VIBE_API_KEY``, is read into
an explicit ``ProviderCredentialSnapshot`` and removed from this process's
environment immediately after reading. It is never printed, logged or
serialized; error messages are scrubbed of it before they are written.
``ProviderCredentialSnapshot.revision`` is the fixed string
``byleave-vibe-set-key-v1``: the helper is a fresh process per call and
reads the currently stored key each time, so the revision identifies the
credential's source and shape (the fixed ``byleave/vibe`` set-key entry),
not a version of the key value — it never derives from the key (no hash),
rotating the key needs no revision change, and no cached credential exists
to invalidate. The revision never enters provider evidence.

The real completion path needs ``--base-url``; without it the helper
answers an error reply (no provider URL is configured in this part — the
pinned loopback contract lands in #123), so no external provider can be
contacted by construction. The ``complete`` parameter is the injection
seam: a stand-in callable replaces the provider call, which is how the
mapping is proven with zero HTTP requests.
"""

from __future__ import annotations

import argparse
import asyncio
import inspect
import json
import os
import sys

CREDENTIAL_ENV = "BYLEAVE_VIBE_API_KEY"

# Longest call line read: the adapter protocol's line limit (8 MiB).
MAX_CALL_LINE_BYTES = 8 * 1024 * 1024

# Longest error message written back (bounded replies).
MAX_MESSAGE_CHARS = 4096

# The credential snapshot's revision: the fixed `byleave/vibe` set-key
# entry, read fresh in a fresh process per call — not a version of the key
# value (see the module docstring).
CREDENTIAL_REVISION = "byleave-vibe-set-key-v1"


def scrub(text, key):
    """Remove the credential value from anything written back, and bound it."""
    if key:
        text = text.replace(key, "(scrubbed)")
    return text[:MAX_MESSAGE_CHARS]


def read_call(stdin):
    """Read the one bounded call line; raise ValueError on a bad shape."""
    data = stdin.buffer.read(MAX_CALL_LINE_BYTES + 1)
    if len(data) > MAX_CALL_LINE_BYTES:
        raise ValueError("the call line is over the protocol's line limit")
    line = data.split(b"\n", 1)[0].strip()
    if not line:
        raise ValueError("no call line on stdin")
    call = json.loads(line.decode("utf-8"))
    if not isinstance(call, dict):
        raise ValueError("the call line is not a JSON object")
    if not isinstance(call.get("system"), str):
        raise ValueError("the call line's system is not a string")
    messages = call.get("messages")
    if not isinstance(messages, list):
        raise ValueError("the call line's messages is not a list")
    for message in messages:
        if not isinstance(message, dict):
            raise ValueError("a message is not an object")
        if message.get("role") not in ("user", "assistant"):
            raise ValueError("a message's role is not user or assistant")
        if not isinstance(message.get("content"), str):
            raise ValueError("a message's content is not a string")
    return call


def parse_args(argv):
    parser = argparse.ArgumentParser(prog="vibe_helper.py")
    parser.add_argument("--model", required=True)
    parser.add_argument("--max-tokens", required=True, type=int)
    parser.add_argument("--timeout-s", type=float, default=120.0)
    parser.add_argument("--base-url", default=None)
    return parser.parse_args(argv)


def read_credential():
    """Read the dedicated variable, then remove it from this environment."""
    key = os.environ.get(CREDENTIAL_ENV, "")
    os.environ.pop(CREDENTIAL_ENV, None)
    if not key:
        raise RuntimeError("no credential in " + CREDENTIAL_ENV)
    return key


def _accepted(callable_, kwargs, required=()):
    """Keep only the kwargs the pinned harness signature accepts.

    The required keys must be accepted explicitly: if the pinned harness
    does not take one (api_style above all), fail loudly rather than silently
    relying on a default — the #120 correction.
    """
    params = inspect.signature(callable_).parameters
    if any(p.kind == inspect.Parameter.VAR_KEYWORD for p in params.values()):
        return dict(kwargs)
    missing = [k for k in required if k not in params]
    if missing:
        raise RuntimeError(
            "the pinned harness signature does not accept "
            + ", ".join(missing)
            + "; refusing to rely on defaults"
        )
    return {k: v for k, v in kwargs.items() if k in params}


def _usage_dict(usage):
    """Map the harness usage to the inner wire usage, defensively."""

    def num(*names):
        for name in names:
            value = getattr(usage, name, None)
            if isinstance(value, bool):
                continue
            if isinstance(value, int):
                return value
            if isinstance(usage, dict) and isinstance(usage.get(name), int):
                return usage[name]
        return 0

    return {
        "input_tokens": num("input_tokens", "prompt_tokens"),
        "output_tokens": num("output_tokens", "completion_tokens"),
        "total_tokens": num("total_tokens"),
        "cache_read_tokens": num("cache_read_tokens", "cached_input_tokens", "cached_tokens"),
        "cache_write_tokens": num("cache_write_tokens"),
        "reasoning_tokens": num("reasoning_tokens"),
    }


def classify_error(exc):
    """Map a harness exception to the inner (http_status, provider_error).

    Best-effort against the harness's error shape (status, rejection,
    explanation, cause type), as observed in the #120 spike; #123's pinned
    harness tightens it.
    """
    status = getattr(exc, "status", None)
    status = status if isinstance(status, int) and not isinstance(status, bool) else None
    rejection = str(getattr(exc, "rejection", None) or "")
    explanation = str(getattr(exc, "explanation", None) or "")
    chain = [type(exc).__name__]
    if exc.__cause__ is not None:
        chain.append(type(exc.__cause__).__name__)
    cause = chain[-1]
    if status == 401 or rejection == "http_unauthorized":
        return (401 if status is None else status), "http_unauthorized"
    if status == 429 and "limit" in explanation.lower():
        return 429, "account_limit"
    if cause == "ConnectError":
        return None, "connect"
    if cause == "EmptyProviderResponse":
        return None, "empty_provider_response"
    if status is not None:
        return status, None
    if any("Stream" in name or "Decode" in name for name in chain):
        return None, "malformed_stream"
    return None, None


async def _completion(call, args, key, complete):
    """Run the one utility completion and return the inner reply object."""
    from mistralai_vibe_local_harness.protocol import (
        RustAssistantMessage,
        RustSystemMessage,
        RustTextContentBlock,
        RustUserMessage,
    )
    from mistralai_vibe_local_harness.vibe import (
        LocalModelRoute,
        LocalRuntimeAdapterConfig,
        ProviderCredentialSnapshot,
        execute_utility_completion,
    )

    messages = [
        RustSystemMessage(content=[RustTextContentBlock(text=call["system"])])
    ]
    for message in call["messages"]:
        cls = RustUserMessage if message["role"] == "user" else RustAssistantMessage
        messages.append(cls(content=[RustTextContentBlock(text=message["content"])]))

    credential = ProviderCredentialSnapshot(
        **_accepted(
            ProviderCredentialSnapshot,
            {
                "token": key,
                "headers": {"Authorization": "Bearer " + key},
                "revision": CREDENTIAL_REVISION,
                "follow_redirects": False,
            },
            required=("token",),
        )
    )

    if not args.base_url:
        return {
            "error": {
                "http_status": None,
                "provider_error": None,
                "message": "no provider URL configured; the pinned loopback "
                "contract lands in #123",
            }
        }

    config = LocalRuntimeAdapterConfig(
        **_accepted(
            LocalRuntimeAdapterConfig,
            {
                "provider": "mistral",
                "backend": "generic",
                "api_style": "openai",
                "base_url": args.base_url,
                "max_tokens": args.max_tokens,
                "completion_budget": None,
                "timeout_s": args.timeout_s,
                "retry_max_elapsed_time_s": 0,
                "retry_max_time_with_sleep_s": 0,
                "credential_wait_s": 0.0,
                "base_env": lambda: {},
                "process_authority": "disabled",
                "follow_redirects": False,
            },
            required=("backend", "api_style"),
        )
    )
    route = LocalModelRoute(
        **_accepted(LocalModelRoute, {"model": args.model}, required=("model",))
    )

    result = await execute_utility_completion(
        messages,
        config=config,
        credential=credential,
        route=route,
        complete=complete,
    )
    return {
        "text": getattr(result, "text", "") or "",
        "finish_reason": getattr(result, "finish_reason", "stop") or "stop",
        "usage": _usage_dict(getattr(result, "usage", None)),
    }


def main(argv=None, stdin=None, stdout=None, complete=None):
    """One call line in, one reply line out; always exits 0 after replying.

    ``complete`` is the injection seam: a stand-in callable is passed through
    to ``execute_utility_completion`` and replaces the provider call, so the
    mapping is proven with zero HTTP requests.
    """
    argv = sys.argv[1:] if argv is None else argv
    stdin = sys.stdin if stdin is None else stdin
    stdout = sys.stdout if stdout is None else stdout
    key = None
    try:
        args = parse_args(argv)
        call = read_call(stdin)
        key = read_credential()
        reply = asyncio.run(_completion(call, args, key, complete))
    except (Exception, SystemExit) as exc:
        status, provider_error = classify_error(exc)
        reply = {
            "error": {
                "http_status": status,
                "provider_error": provider_error,
                "message": scrub(str(exc), key),
            }
        }
    stdout.write(json.dumps(reply, separators=(",", ":")) + "\n")
    stdout.flush()
    return 0


if __name__ == "__main__":
    sys.exit(main())
