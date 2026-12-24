"""Code Arena as a Harbor external (installed) agent.

UNVERIFIED: written from memory of Harbor's installed-agent shape (a class with a name, install steps run in the task's
container, and the commands to run the agent), without reading Harbor's source or documentation (no network was
used). The base class and method names below may be wrong or have changed. `adapter.py` is the part that was run (see
dry_run.py); this file is the thin layer to adapt once Harbor's current interface has been read. Without Harbor
installed the module still imports, with a stand-in base class, so its tests run.
"""
import os
import shlex
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)

try:  # the names are recalled, not checked
    from harbor.agents.installed.base import BaseInstalledAgent, ExecInput  # type: ignore
except Exception:  # Harbor is not installed here

    class BaseInstalledAgent:  # a stand-in with the one thing this file needs
        def __init__(self, *args, **kwargs):
            self.model_name = kwargs.get("model_name")

    class ExecInput:
        def __init__(self, command, env=None, timeout_sec=None):
            self.command, self.env, self.timeout_sec = command, env or {}, timeout_sec


# What runs in the task's container: the same as adapter.INNER, with the log folder Harbor gives.
RUN = (
    'code-arena -p {instruction} --benchmark --mode yolo --output stream-json {model} > {logs}/stream.jsonl; rc=$?; '
    "code-arena export --trajectory --out {logs}/trajectory.jsonl --spill {logs}/spill; exit $rc"
)


class CodeArenaAgent(BaseInstalledAgent):
    LOGS = "/logs/agent"

    @staticmethod
    def name():
        return "code-arena"

    @property
    def _install_agent_template_path(self):
        return os.path.join(HERE, "install.sh")

    def create_run_agent_commands(self, instruction):
        model = f"--model {shlex.quote(self.model_name)}" if getattr(self, "model_name", None) else ""
        cmd = RUN.format(instruction=shlex.quote(instruction), model=model, logs=self.LOGS)
        env = {k: os.environ[k] for k in ("ARENA_GATEWAY_URL", "ARENA_API_KEY", "CODE_ARENA_SEED", "CODE_ARENA_TEMPERATURE") if k in os.environ}
        env["CODE_ARENA_BENCHMARK"] = "1"
        env["ARENA_PROJECT"] = os.environ.get("EVAL_PROJECT") or "eval"
        return [ExecInput(command=f"mkdir -p {self.LOGS} && {cmd}", env=env)]
