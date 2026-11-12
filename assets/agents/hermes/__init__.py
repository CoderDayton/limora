"""Installed by Limora (limora-resume).

Tells the Limora session this Hermes runs in which conversation is open, so
it can be resumed in it after a restart. Does nothing outside a Limora
session.
"""

import json
import os

# Gateway and cron sessions are not the conversation in the pane.
_INTERACTIVE = {"cli", "tui"}
# The id last written, so `pre_llm_call` writes only on a change.
_reported = None


def _report(**kwargs) -> None:
    global _reported
    folder = os.environ.get("LIMORA_SESSION")
    session_id = kwargs.get("session_id")
    if not folder or kwargs.get("platform") not in _INTERACTIVE:
        return
    if not isinstance(session_id, str) or not session_id or session_id == _reported:
        return
    body = {
        "agent": "hermes",
        "pid": os.getpid(),
        "thread": "",
        "hook": {"session_id": session_id, "cwd": os.getcwd()},
    }
    temporary = os.path.join(folder, f".agent.{os.getpid()}")
    try:
        with open(temporary, "w", encoding="utf-8") as file:
            json.dump(body, file)
            file.write("\n")
        os.replace(temporary, os.path.join(folder, "agent.json"))
        _reported = session_id
    except OSError:
        pass


def register(ctx):
    ctx.register_hook("on_session_start", _report)
    ctx.register_hook("on_session_reset", _report)
    # A resumed session reports on its first turn.
    ctx.register_hook("pre_llm_call", _report)
