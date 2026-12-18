"""Tests for eval/run.py, with a fake model server and a fake agent (no Docker, no network beyond 127.0.0.1)."""
import http.server
import json
import os
import sys
import tempfile
import threading
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import run  # noqa: E402

GOOD = "def fizz(n):\n    if n % 15 == 0:\n        return 'FizzBuzz'\n    if n % 3 == 0:\n        return 'Fizz'\n    if n % 5 == 0:\n        return 'Buzz'\n    return str(n)\n"
BAD = "def fizz(n):\n    return str(n)\n"


class Model(http.server.BaseHTTPRequestHandler):
    reply = GOOD
    seen = []

    def do_POST(self):
        n = int(self.headers.get("content-length", 0))
        Model.seen.append((self.path, json.loads(self.rfile.read(n)), self.headers.get("authorization")))
        content = json.dumps({"file": "fizz.py", "content": Model.reply})
        out = json.dumps({"choices": [{"message": {"content": content}}],
                          "usage": {"prompt_tokens": 1000, "completion_tokens": 200}}).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)

    def log_message(self, *a):
        pass


class RunnerTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model)
        threading.Thread(target=cls.srv.serve_forever, daemon=True).start()
        cls.url = f"http://127.0.0.1:{cls.srv.server_port}"

    @classmethod
    def tearDownClass(cls):
        cls.srv.shutdown()

    def go(self, reply, extra=()):
        Model.reply = reply
        Model.seen.clear()
        out = tempfile.mkdtemp()
        env = {"EVAL_MODEL": "pinned-model", "EVAL_BASE_URL": self.url, "EVAL_API_KEY": "sk-secret-123"}
        old = {k: os.environ.get(k) for k in env}
        os.environ.update(env)
        try:
            code = run.main(["--task", "fizz", "--out", out, "--agent-cmd",
                             f"{sys.executable} {os.path.join(HERE, 'fake_agent.py')}", *extra])
        finally:
            for k, v in old.items():
                if v is None:
                    os.environ.pop(k, None)
                else:
                    os.environ[k] = v
        with open(os.path.join(out, "results.json"), encoding="utf-8") as f:
            return code, json.load(f), out

    def test_a_correct_answer_passes_and_the_numbers_are_recorded(self):
        code, doc, out = self.go(GOOD, ["--runs", "2"])
        self.assertEqual(code, 0)
        self.assertEqual(doc["schema"], 1)
        self.assertEqual(doc["model"], "pinned-model")
        self.assertEqual(doc["summary"]["passed"], 2)
        r = doc["runs"][0]
        self.assertEqual((r["task"], r["passed"], r["exit_reason"], r["steps"]), ("fizz", True, "completed", 1))
        self.assertEqual((r["input_tokens"], r["output_tokens"]), (1000, 200))
        self.assertIsNone(r["cost_usd"])  # no prices file: no cost is claimed
        self.assertTrue(os.path.isfile(os.path.join(out, r["trajectory"])))
        self.assertEqual(Model.seen[0][1]["model"], "pinned-model")

    def test_a_wrong_answer_fails_its_check(self):
        _, doc, _ = self.go(BAD)
        self.assertFalse(doc["runs"][0]["passed"])
        self.assertEqual(doc["summary"]["pass_rate"], 0.0)

    def test_cost_comes_from_the_prices_file_only(self):
        with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False) as f:
            json.dump({"pinned-model": {"input": 1.0, "output": 10.0}}, f)
        _, doc, _ = self.go(GOOD, ["--prices", f.name])
        self.assertAlmostEqual(doc["runs"][0]["cost_usd"], 0.003)

    def test_the_key_is_in_no_output_file(self):
        _, doc, out = self.go(GOOD)
        for root, _, files in os.walk(out):
            for name in files:
                with open(os.path.join(root, name), encoding="utf-8") as fh:
                    self.assertNotIn("sk-secret-123", fh.read(), name)

    def test_the_cost_cap_stops_new_runs(self):
        with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False) as f:
            json.dump({"pinned-model": {"input": 1.0, "output": 10.0}}, f)
        _, doc, _ = self.go(GOOD, ["--prices", f.name, "--runs", "5", "--max-cost-usd", "0.004"])
        self.assertEqual(len(doc["runs"]), 2)
        self.assertIn("cost cap", doc["stopped"])

    def test_without_a_pinned_model_it_refuses(self):
        for k in ("EVAL_MODEL", "EVAL_BASE_URL"):
            os.environ.pop(k, None)
        self.assertEqual(run.main(["--agent-cmd", "true"]), 2)

    def test_the_tasks_are_well_formed_and_their_checks_fail_before_the_work(self):
        import shutil
        import subprocess
        tasks = run.load_tasks(os.path.join(HERE, "tasks"), None)
        self.assertGreaterEqual(len(tasks), 5)
        for t in tasks:
            self.assertTrue(t["instruction"].strip())
            work = tempfile.mkdtemp()
            files = os.path.join(t["dir"], "files")
            if os.path.isdir(files):
                shutil.copytree(files, work, dirs_exist_ok=True)
            c = subprocess.run(["sh", "-c", t["check"]], cwd=work, capture_output=True)
            self.assertNotEqual(c.returncode, 0, t["id"] + " passes before any work")


if __name__ == "__main__":
    unittest.main()
