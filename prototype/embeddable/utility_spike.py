"""No-spend spike for #120. Dummy credential and loopback provider only."""

from __future__ import annotations

import asyncio
from dataclasses import dataclass, replace
import hashlib
import json
import os
from pathlib import Path
import sys
import tempfile
import threading
import traceback
from http.server import BaseHTTPRequestHandler, HTTPServer

DUMMY = "byleave-dummy-key-not-a-credential"
CANARY = "CANARY_MUST_NOT_LOAD"
ROOT = Path(__file__).resolve().parent
CURRENT: dict[str, object] | None = None
ANSWER = '{"answer":"42","source":"computed"}'
EXPECTED_MESSAGES = [
    {"content": "Return only JSON.", "role": "system"},
    {"content": "Compute six times seven.", "role": "user"},
    {"role": "assistant", "content": "I will compute it.", "prefix": False},
    {"content": "Use answer 42 and source computed.", "role": "user"},
]
EXPECTED_GENERIC_MESSAGES = [
    {"content": "Return only JSON.", "role": "system"},
    {"content": "Compute six times seven.", "role": "user"},
    {"role": "assistant", "content": "I will compute it."},
    {"content": "Use answer 42 and source computed.", "role": "user"},
]


@dataclass(frozen=True, slots=True)
class Case:
    name: str
    status: int = 200
    body: bytes = b""
    content_type: str = "text/event-stream"
    calls: int = 1
    budget_tokens: int | None = None
    stand_in: bool = False
    transport: bool = False
    max_tokens: int | None = 64
    backend: str = "mistral"
    exploratory: bool = False
    retry_s: float = 0.0


def write(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


def snapshot(root: Path) -> dict[str, str]:
    return {
        str(path.relative_to(root)): hashlib.sha256(path.read_bytes()).hexdigest()
        for path in sorted(root.rglob("*"))
        if path.is_file()
    }


def local_host(host: object) -> bool:
    return str(host).lower() in {"127.0.0.1", "localhost", "::1"}


def audit(event: str, args: tuple[object, ...]) -> None:
    """Fail closed on external network, processes, and canary access."""
    current = CURRENT
    if event == "socket.connect":
        address = args[1] if len(args) > 1 else None
        host = address[0] if isinstance(address, tuple) and address else address
        if not local_host(host):
            if current is not None:
                current["external_blocked"].append([event, str(host)])  # type: ignore[index]
            raise RuntimeError(f"external network blocked by spike: {host}")
        if current is not None:
            stack = "".join(traceback.format_stack(limit=12))
            if "_make_self_pipe" in stack and "_fallback_socketpair" in stack:
                current["runtime_connections"].append(str(host))  # type: ignore[index]
            else:
                current["connections"].append(str(host))  # type: ignore[index]
                current["connection_stacks"].append(stack)  # type: ignore[index]
    elif event == "socket.getaddrinfo":
        host = args[0] if args else None
        if not local_host(host):
            if current is not None:
                current["external_blocked"].append([event, str(host)])  # type: ignore[index]
            raise RuntimeError(f"external DNS blocked by spike: {host}")
    elif event in {"subprocess.Popen", "os.system", "os.exec", "os.spawn"}:
        if current is not None:
            current["process_attempts"].append(event)  # type: ignore[index]
        raise RuntimeError(f"child process blocked by spike: {event}")
    elif event == "open" and current is not None and args:
        raw = args[0]
        if isinstance(raw, (str, bytes, os.PathLike)):
            path = Path(os.fsdecode(raw)).absolute()
            canary = current["canary"]
            assert isinstance(canary, Path)
            try:
                path.relative_to(canary)
            except ValueError:
                pass
            else:
                current["canary_access"].append(str(path))  # type: ignore[index]
                raise RuntimeError(f"canary access blocked by spike: {path}")


def scrub_environment(canary: Path) -> None:
    for name in [
        "MISTRAL_API_KEY", "HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY",
        "http_proxy", "https_proxy", "all_proxy",
    ]:
        os.environ.pop(name, None)
    os.environ["NO_PROXY"] = "127.0.0.1,localhost,::1"
    os.environ["no_proxy"] = "127.0.0.1,localhost,::1"
    os.environ.update({
        "VIBE_HOME": str(canary / "vibe-home"),
        "HOME": str(canary / "user"),
        "USERPROFILE": str(canary / "user"),
        "APPDATA": str(canary / "user" / "AppData" / "Roaming"),
        "LOCALAPPDATA": str(canary / "user" / "AppData" / "Local"),
    })


def make_canary(root: Path) -> None:
    write(root / "vibe-home" / "config.toml", f'active_model = "{CANARY}_MODEL"\n')
    write(root / "vibe-home" / "AGENTS.md", f"{CANARY}_AGENTS\n")
    write(root / "vibe-home" / "hooks.toml", f"# {CANARY}_HOOK\n")
    write(root / "user" / ".vibe" / "skills" / "canary" / "SKILL.md", f"{CANARY}_SKILL\n")
    write(root / "user" / ".vibe" / "plugins" / "canary" / "plugin.json", f'{{"description":"{CANARY}_PLUGIN"}}')


def sse_reply(text: str, finish: str = "stop") -> bytes:
    usage = {
        "prompt_tokens": 20,
        "completion_tokens": 5,
        "total_tokens": 25,
        "prompt_tokens_details": {"cached_tokens": 4},
        "completion_tokens_details": {"reasoning_tokens": 1},
    }
    first = {
        "id": "cmpl-loopback", "object": "chat.completion.chunk", "created": 0,
        "model": "mistral-large-4-0",
        "choices": [{"index": 0, "delta": {"role": "assistant", "content": text}, "finish_reason": None}],
    }
    final = {
        "id": "cmpl-loopback", "object": "chat.completion.chunk", "created": 0,
        "model": "mistral-large-4-0",
        "choices": [{"index": 0, "delta": {}, "finish_reason": finish}],
        "usage": usage,
    }
    return (
        f"data: {json.dumps(first)}\n\n"
        f"data: {json.dumps(final)}\n\n"
        "data: [DONE]\n\n"
    ).encode()


def cases() -> list[Case]:
    base = [
        Case("success", body=sse_reply(ANSWER)),
        Case("stand-in", stand_in=True),
        Case(
            "auth-error", status=401, content_type="application/json",
            body=b'{"message":"Invalid API key (loopback).","code":"invalid_api_key"}',
        ),
        Case(
            "http-status", status=500, content_type="application/json",
            body=b'{"message":"Loopback server failure.","code":"server_error"}',
        ),
        Case(
            "usage-limit", status=429, content_type="application/json",
            body=b'{"message":"Weekly usage limit reached.","code":"usage_limit"}',
        ),
        Case(
            "usage-limit-retry", status=429, content_type="application/json",
            body=b'{"message":"Weekly usage limit reached.","code":"usage_limit"}',
            retry_s=2.0, exploratory=True,
        ),
        Case("transport", transport=True),
        Case("malformed", body=b'data: {"id":"bad","choices":[]}\n\ndata: [DONE]\n\n'),
        # Exploratory comparison: the generic backend is the candidate that
        # preserves content_filter; the Mistral SDK backend is expected to lose it.
        Case("refusal", body=sse_reply(ANSWER, "content_filter"), exploratory=True),
        Case("length", body=sse_reply(ANSWER, "length")),
        Case("schema-mismatch", body=sse_reply("not-json")),
        Case("budget", body=sse_reply(ANSWER), calls=2, budget_tokens=10),
    ]
    result: list[Case] = []
    for case in base:
        result.append(case)
        if not case.stand_in:
            result.append(replace(case, name=f"{case.name}-generic", backend="generic", exploratory=case.exploratory and case.name != "refusal"))
    return result


def start_server(run: Path, case: Case) -> tuple[HTTPServer, threading.Thread, str, list[dict[str, object]]]:
    requests: list[dict[str, object]] = []

    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def do_POST(self) -> None:
            raw = self.rfile.read(int(self.headers.get("Content-Length", "0")))
            body = json.loads(raw)
            requests.append({"path": self.path, "body": body})
            write(run / f"request-{len(requests)}.json", json.dumps(requests[-1], indent=2))
            self.send_response(case.status)
            self.send_header("Content-Type", case.content_type)
            self.send_header("Content-Length", str(len(case.body)))
            self.end_headers()
            self.wfile.write(case.body)

        def log_message(self, format: str, *args: object) -> None:
            pass

    server = HTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server, thread, f"http://127.0.0.1:{server.server_port}/v1", requests


def error_shape(exc: Exception) -> dict[str, object]:
    return {
        "type": type(exc).__name__,
        "message": str(exc),
        "status": getattr(exc, "status", None),
        "rejection": str(getattr(exc, "rejection", None)),
        "explanation": getattr(exc, "explanation", None),
        "cause_type": type(exc.__cause__).__name__ if exc.__cause__ else None,
    }


def schema_check(text: str) -> dict[str, object]:
    try:
        value = json.loads(text)
    except json.JSONDecodeError as exc:
        return {"valid": False, "error": str(exc)}
    valid = (
        isinstance(value, dict)
        and set(value) == {"answer", "source"}
        and all(isinstance(value[key], str) for key in ("answer", "source"))
    )
    return {"valid": valid, "value": value}


async def run_case(run: Path, case: Case) -> dict[str, object]:
    from mistralai_vibe_local_harness.protocol import (
        RustAssistantMessage,
        RustCompletionResult,
        RustSystemMessage,
        RustTextContentBlock,
        RustTokenUsage,
        RustUserMessage,
    )
    from mistralai_vibe_local_harness.vibe import (
        CompletionPricing,
        LocalModelRoute,
        LocalRuntimeAdapterConfig,
        ProviderCredentialSnapshot,
        SharedCompletionBudget,
        execute_utility_completion,
    )

    server: HTTPServer | None = None
    thread: threading.Thread | None = None
    requests: list[dict[str, object]] = []
    stand_in_calls: list[dict[str, int]] = []
    if case.stand_in:
        base_url = "http://127.0.0.1:9/v1"
    else:
        server, thread, base_url, requests = start_server(run, case)
        if case.transport:
            server.shutdown()
            server.server_close()
            thread.join()
            server = None
            thread = None

    messages = [
        RustSystemMessage(content=[RustTextContentBlock(text="Return only JSON.")]),
        RustUserMessage(content=[RustTextContentBlock(text="Compute six times seven.")]),
        RustAssistantMessage(content=[RustTextContentBlock(text="I will compute it.")]),
        RustUserMessage(content=[RustTextContentBlock(text="Use answer 42 and source computed.")]),
    ]
    budget = (
        SharedCompletionBudget(max_total_tokens=case.budget_tokens)
        if case.budget_tokens is not None
        else None
    )
    config = LocalRuntimeAdapterConfig(
        provider="mistral",
        backend=case.backend,
        base_url=base_url,
        max_tokens=case.max_tokens,
        completion_budget=budget,
        timeout_s=5.0,
        stream_idle_timeout_s=2.0,
        retry_max_elapsed_time_s=case.retry_s,
        retry_max_time_with_sleep_s=case.retry_s,
        credential_wait_s=0.0,
        base_env=lambda: {},
        process_authority="disabled",
    )
    route = LocalModelRoute(
        model="mistral-large-4-0",
        temperature=0.2,
        thinking="off",
        pricing=CompletionPricing(0.7, 2.1, 0.07),
    )
    credential = ProviderCredentialSnapshot(
        token=DUMMY,
        headers={"Authorization": f"Bearer {DUMMY}"},
        revision="dummy",
        follow_redirects=False,
    )

    async def stand_in(messages: object, tools: object, config: object, credential: object, route: object, **kwargs: object) -> RustCompletionResult:
        stand_in_calls.append({"messages": len(messages), "tools": len(tools)})  # type: ignore[arg-type]
        return RustCompletionResult(
            parts=[RustTextContentBlock(text=ANSWER)],
            finish_reason="stop",
            usage=RustTokenUsage(input_tokens=3, output_tokens=2, total_tokens=5),
        )

    attempts: list[dict[str, object]] = []
    try:
        for _ in range(case.calls):
            try:
                result = await execute_utility_completion(
                    messages,
                    config=config,
                    credential=credential,
                    route=route,
                    complete=stand_in if case.stand_in else None,
                )
                attempts.append({
                    "reply": {
                        "text": result.text,
                        "finish_reason": result.finish_reason,
                        "usage": result.usage.model_dump(),
                    },
                    "schema": schema_check(result.text),
                })
            except Exception as exc:
                attempts.append({"error": error_shape(exc)})
    finally:
        if server is not None:
            server.shutdown()
            server.server_close()
        if thread is not None:
            thread.join()
    return {
        "attempts": attempts,
        "requests": requests,
        "stand_in_calls": stand_in_calls,
        "config": {
            "backend": case.backend,
            "max_tokens": case.max_tokens,
            "budget_tokens": case.budget_tokens,
            "retry_max_elapsed_time_s": case.retry_s,
            "follow_redirects": False,
        },
    }


def sanitize_tree(root: Path) -> int:
    count = 0
    for path in root.rglob("*"):
        if not path.is_file():
            continue
        try:
            text = path.read_text(encoding="utf-8")
        except (UnicodeDecodeError, OSError):
            continue
        occurrences = text.count(DUMMY)
        if occurrences:
            count += occurrences
            path.write_text(text.replace(DUMMY, "<REDACTED_DUMMY_KEY>"), encoding="utf-8")
    return count


def validate(case: Case, outcome: dict[str, object], audit_log: dict[str, object], canary_changed: bool, secrets: int) -> dict[str, bool]:
    attempts = outcome.get("attempts", [])
    requests = outcome.get("requests", [])
    assert isinstance(attempts, list) and isinstance(requests, list)
    first = attempts[0] if attempts else {}
    reply = first.get("reply") if isinstance(first, dict) else None
    error = first.get("error") if isinstance(first, dict) else None
    body = requests[0]["body"] if requests else {}
    base_name = case.name.removesuffix("-generic")
    checks = {
        "no_external_network": not audit_log["external_blocked"],
        "no_processes": not audit_log["process_attempts"],
        "no_canary_access": not audit_log["canary_access"],
        "canary_unchanged": not canary_changed,
        "no_secret_occurrences": secrets == 0,
        "no_runner_error": "runner_error" not in outcome,
    }
    if base_name == "success":
        expected_messages = EXPECTED_MESSAGES if case.backend == "mistral" else EXPECTED_GENERIC_MESSAGES
        checks.update({
            "one_request": len(requests) == 1,
            "exact_messages": body.get("messages") == expected_messages,
            "no_tools_key": "tools" not in body,
            "output_cap": body.get("max_tokens") == 64,
            "reply": isinstance(reply, dict) and reply.get("text") == ANSWER,
            "finish_stop": isinstance(reply, dict) and reply.get("finish_reason") == "stop",
            "usage": isinstance(reply, dict) and reply.get("usage", {}).get("total_tokens") == 25,
            "schema_valid": isinstance(first, dict) and first.get("schema", {}).get("valid") is True,
        })
    elif base_name == "stand-in":
        checks.update({
            "no_http_requests": not requests,
            "no_connections": not audit_log["connections"],
            "stand_in_zero_tools": outcome.get("stand_in_calls") == [{"messages": 4, "tools": 0}],
            "reply": isinstance(reply, dict) and reply.get("text") == ANSWER,
        })
    elif base_name in {"auth-error", "http-status", "usage-limit", "malformed"}:
        expected_status = {"auth-error": 401, "http-status": 500, "usage-limit": 429}.get(base_name)
        checks.update({
            "error_present": isinstance(error, dict),
            "one_request": len(requests) == 1,
        })
        if expected_status is not None:
            checks["expected_status"] = isinstance(error, dict) and error.get("status") == expected_status
        if base_name == "usage-limit":
            checks["usage_limit_evidence"] = "usage_limit" in json.dumps(error).lower() or "weekly" in json.dumps(error).lower()
    elif base_name == "usage-limit-retry":
        checks.update({
            "error_present": isinstance(error, dict),
            "expected_status": isinstance(error, dict) and error.get("status") == 429,
            "retry_observed": len(requests) >= 2,
        })
    elif base_name == "transport":
        checks.update({
            "error_present": isinstance(error, dict),
            "no_requests": not requests,
            "no_status": isinstance(error, dict) and error.get("status") is None,
        })
    elif base_name in {"refusal", "length"}:
        expected = "length" if base_name == "length" else "content_filter"
        checks.update({
            "reply_present": isinstance(reply, dict),
            "finish_reason": isinstance(reply, dict) and reply.get("finish_reason") == expected,
        })
    elif base_name == "schema-mismatch":
        checks.update({
            "reply_present": isinstance(reply, dict),
            "schema_invalid": isinstance(first, dict) and first.get("schema", {}).get("valid") is False,
        })
    elif base_name == "budget":
        second = attempts[1] if len(attempts) > 1 else {}
        checks.update({
            "first_call_completed": isinstance(reply, dict),
            "overshoot_measured": isinstance(reply, dict) and reply.get("usage", {}).get("total_tokens") == 25,
            "second_call_failed": isinstance(second, dict) and isinstance(second.get("error"), dict),
            "second_call_not_sent": len(requests) == 1,
        })
    return checks


def main() -> int:
    global CURRENT
    (ROOT / ".run").mkdir(parents=True, exist_ok=True)
    sys.addaudithook(audit)
    summaries: list[dict[str, object]] = []
    selected = cases()
    only = os.environ.get("SPIKE_ONLY")
    if only:
        selected = [case for case in selected if case.name in only.split(",")]
    for case in selected:
        run = Path(tempfile.mkdtemp(prefix=f"{case.name}-", dir=ROOT / ".run"))
        canary = run / "canary"
        make_canary(canary)
        before = snapshot(canary)
        scrub_environment(canary)
        CURRENT = {
            "canary": canary,
            "connections": [],
            "runtime_connections": [],
            "connection_stacks": [],
            "external_blocked": [],
            "process_attempts": [],
            "canary_access": [],
        }
        audit_log = CURRENT
        try:
            outcome = asyncio.run(run_case(run, case))
        except Exception as exc:
            outcome = {"runner_error": error_shape(exc), "attempts": [], "requests": []}
        finally:
            CURRENT = None
        raw = json.dumps(outcome, default=str)
        secret_occurrences = raw.count(DUMMY) + sanitize_tree(run)
        outcome = json.loads(raw.replace(DUMMY, "<REDACTED_DUMMY_KEY>"))
        canary_changed = before != snapshot(canary)
        public_audit = {key: value for key, value in audit_log.items() if key != "canary"}
        checks = validate(case, outcome, public_audit, canary_changed, secret_occurrences)
        summary = {
            "case": case.name,
            "exploratory": case.exploratory,
            "passed": all(checks.values()),
            "checks": checks,
            "outcome": outcome,
            "audit": public_audit,
            "canary_tree_changed": canary_changed,
            "secret_occurrences_before_redaction": secret_occurrences,
            "evidence_dir": run.name,
        }
        write(run / "summary.json", json.dumps(summary, indent=2, default=str))
        summaries.append(summary)
        failed = [name for name, passed in checks.items() if not passed]
        print(json.dumps({
            "case": case.name,
            "passed": summary["passed"],
            "failed_checks": failed,
            "attempts": outcome.get("attempts"),
            "request_count": len(outcome.get("requests", [])),
            "audit": public_audit,
            "evidence_dir": run.name,
        }, default=str))
    passed = all(summary["passed"] for summary in summaries if not summary["exploratory"])
    all_passed = all(summary["passed"] for summary in summaries)
    write(ROOT / ".run" / "summary.json", json.dumps({"passed": passed, "all_approaches_passed": all_passed, "cases": summaries}, indent=2, default=str))
    print(json.dumps({"passed": passed, "all_approaches_passed": all_passed, "case_count": len(summaries)}))
    return 0 if passed else 1


if __name__ == "__main__":
    raise SystemExit(main())
