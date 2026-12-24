"""Tests of the adapter's pieces (eval/harbor) and the viewer's static properties. The container dry run is skipped
when no usable image is already on this machine; nothing here pulls an image or uses the network."""
import json
import os
import re
import subprocess
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "harbor"))
import adapter  # noqa: E402
import atif  # noqa: E402
import dry_run  # noqa: E402

EXPORT = [
    {"type": "session", "schema": 1, "session": "s1", "model": "m", "mode": "yolo"},
    {"type": "step", "seq": 1, "role": "user", "content": "do it"},
    {"type": "step", "seq": 2, "role": "assistant", "content": "", "reasoning": "hmm", "usage": {"prompt": 10, "completion": 2},
     "tool_calls": [{"id": "c1", "name": "run_shell", "arguments": "{\"command\":\"ls\"}"}, {"id": "c2", "name": "x", "arguments": "not json"}]},
    {"type": "step", "seq": 3, "role": "tool", "tool_call_id": "c1", "content": "(cut)", "output_full": {"id": "r1", "kept": True, "text": "WHOLE"}},
    {"type": "step", "seq": 4, "role": "tool", "tool_call_id": "c2", "content": "(cut)", "output_full": {"id": "r2", "kept": True, "file": "s1-r2.txt"}},
    {"type": "step", "seq": 5, "role": "assistant", "content": "done", "usage": {"prompt": 20, "completion": 3, "cost": 0.5}},
]


class Atif(unittest.TestCase):
    def test_results_become_the_observation_of_the_step_that_called_them_with_the_whole_output(self):
        d = atif.to_atif(EXPORT, "1.2.3")
        self.assertEqual(atif.problems(d), [])
        self.assertEqual(d["schema_version"], "ATIF-like")
        self.assertEqual([s["source"] for s in d["steps"]], ["user", "agent", "agent"])
        calls = d["steps"][1]
        self.assertEqual(calls["tool_calls"][0]["arguments"], {"command": "ls"})
        self.assertEqual(calls["tool_calls"][1]["arguments"], {"raw": "not json"})
        r = calls["observation"]["results"]
        self.assertEqual((r[0]["content"], r[1].get("content_file")), ("WHOLE", "s1-r2.txt"))
        self.assertEqual(d["final_metrics"], {"total_steps": 3, "total_prompt_tokens": 30, "total_completion_tokens": 5, "total_cost_usd": 0.5})
        self.assertEqual(d["agent"], {"name": "code-arena", "version": "1.2.3", "model_name": "m"})

    def test_a_result_with_no_call_is_kept_and_a_broken_document_is_named(self):
        d = atif.to_atif(EXPORT[:1] + [{"type": "step", "role": "tool", "tool_call_id": "zz", "content": "late"}])
        self.assertEqual(d["steps"][0]["observation"]["results"][0]["content"], "late")
        d["steps"][0]["step_id"] = 7
        self.assertTrue(any("step_id" in p for p in atif.problems(d)))
        self.assertTrue(atif.problems({}))


class Adapter(unittest.TestCase):
    def test_the_container_command_never_pulls_holds_no_secret_and_reads_the_instruction_from_the_environment(self):
        os.environ["ARENA_API_KEY"] = "sk-secret-value"
        try:
            cmd = adapter.docker_cmd("img:1", "/b/code-arena", "/w", "/l", "/h", "none", "--max-turns 3")
        finally:
            del os.environ["ARENA_API_KEY"]
        self.assertEqual(cmd[cmd.index("--pull") + 1], "never")
        self.assertIn("ARENA_API_KEY", cmd)
        self.assertNotIn("sk-secret-value", " ".join(cmd))
        self.assertIn("CODE_ARENA_BENCHMARK=1", cmd)
        self.assertIn("ARENA_PROJECT=" + (os.environ.get("EVAL_PROJECT") or "eval"), cmd)
        self.assertIn("/b/code-arena:/usr/local/bin/code-arena:ro", cmd)
        self.assertIn('"$CA_INSTRUCTION"', cmd[-1])
        self.assertEqual(cmd[cmd.index("--network") + 1], "none")

    def test_a_key_the_model_printed_is_taken_out_of_every_output_file(self):
        with tempfile.TemporaryDirectory() as d:
            os.makedirs(os.path.join(d, "spill"))
            for name in ("stream.jsonl", "spill/x.txt"):
                with open(os.path.join(d, name), "w") as f:
                    f.write("env: ARENA_API_KEY=sk-secret-value\nok\n")
            with open(os.path.join(d, "clean.txt"), "w") as f:
                f.write("nothing\n")
            self.assertEqual(adapter.scrub_dir(d, ["sk-secret-value", None]), 2)
            for name in ("stream.jsonl", "spill/x.txt"):
                with open(os.path.join(d, name)) as f:
                    text = f.read()
                self.assertNotIn("sk-secret-value", text)
                self.assertIn("[key]", text)

    def test_the_harbor_class_builds_its_command_without_harbor(self):
        sys.path.insert(0, os.path.join(HERE, "harbor"))
        import code_arena_agent as c
        a = c.CodeArenaAgent(model_name="m x")
        run = a.create_run_agent_commands("fix 'it'; rm -rf /")[0]
        self.assertIn("--benchmark", run.command)
        self.assertIn("'fix '\"'\"'it'\"'\"'; rm -rf /'", run.command)
        self.assertEqual(run.env["CODE_ARENA_BENCHMARK"], "1")
        self.assertEqual(run.env["ARENA_PROJECT"], os.environ.get("EVAL_PROJECT") or "eval")


class DryRun(unittest.TestCase):
    def test_the_stand_in_agent_runs_in_a_local_image_and_comes_out_as_a_valid_document(self):
        try:
            have = dry_run.local_images()
        except FileNotFoundError:
            self.skipTest("no docker")
        image = next((i for i in dry_run.PREFERRED if i in have), None)
        if not image:
            self.skipTest("no usable image on this machine (none is pulled)")
        with tempfile.TemporaryDirectory() as out:
            self.assertEqual(dry_run.dry_run(image, out), [])


class Viewer(unittest.TestCase):
    def setUp(self):
        with open(os.path.join(HERE, "viewer.html"), encoding="utf-8") as f:
            self.html = f.read()

    def test_it_loads_nothing_from_anywhere(self):
        self.assertNotRegex(self.html, r"<script[^>]+src=")
        self.assertNotRegex(self.html, r"<link[^>]+href=")
        self.assertNotRegex(self.html, r"https?://")
        for banned in ("fetch(", "XMLHttpRequest", "WebSocket", "import(", "eval(", "innerHTML", "document.write"):
            self.assertNotIn(banned, self.html, banned)
        self.assertIn("default-src 'none'", self.html)

    def test_its_script_is_well_formed_where_node_is_there_to_say(self):
        js = re.search(r"<script>(.*)</script>", self.html, re.S).group(1)
        node = subprocess.run(["sh", "-c", "command -v node"], capture_output=True, text=True).stdout.strip()
        if not node:
            self.skipTest("no node on this machine")
        with tempfile.NamedTemporaryFile("w", suffix=".js", delete=False) as f:
            f.write(js)
        try:
            self.assertEqual(subprocess.run([node, "--check", f.name], capture_output=True).returncode, 0)
        finally:
            os.unlink(f.name)


if __name__ == "__main__":
    unittest.main()
