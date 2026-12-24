"""Tests for eval/compare.py and run.py's two arms, with a stand-in for the agent (no Docker, no model, no network)."""
import contextlib
import io
import json
import os
import sys
import tempfile
import unittest
from unittest import mock

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import compare  # noqa: E402
import run  # noqa: E402

PYTHON = ["fault-python-inventory-1", "fault-python-schedule-1", "second-python"]


def a_run(task, n, passed, **more):
    return {"task": task, "run": n, "passed": passed, "input_tokens": 10, "output_tokens": 5, "wall_ms": 100,
            "cost_usd": None, "edit_failures": {}, "tests_broken": [], **more}


class IntervalTest(unittest.TestCase):
    def test_against_the_paired_formula_by_hand(self):
        # 100 tasks: A alone passed 5, B alone 20. (20 - 5) / 102, and the spread of 5.5 and 20.5.
        d = [1] * 20 + [-1] * 5 + [0] * 75
        mean, low, high = compare.interval(d)
        self.assertAlmostEqual(mean, 0.15)
        middle, spread = 15 / 102, 1.959964 * (26 - 15 * 15 / 102) ** 0.5 / 102
        self.assertAlmostEqual(low, middle - spread)
        self.assertAlmostEqual(high, middle + spread)
        self.assertEqual(compare.verdict((mean, low, high), 100), "B passes more")

    def test_no_difference_is_no_proof_of_none(self):
        _, low, high = compare.interval([0] * 48)
        self.assertTrue(low < 0 < high)
        self.assertIn("too small to decide", compare.verdict((0, low, high), 48))

    def test_few_tasks_decide_nothing_even_when_all_agree(self):
        self.assertIn("too small", compare.verdict(compare.interval([1] * 10), 10))
        self.assertEqual(compare.verdict(compare.interval([-1] * 30), 30), "A passes more")
        self.assertIsNone(compare.interval([]))

    def test_a_task_done_often_counts_once(self):
        many = [a_run("t", n, True) for n in range(50)]
        none = [a_run("t", n, False) for n in range(50)]
        c = compare.paired(none, many)
        self.assertEqual((c["tasks"], c["pairs"], c["difference"]), (1, 50, 1.0))
        self.assertIn("too small", c["verdict"])


class PairingTest(unittest.TestCase):
    def test_only_what_both_did_is_compared(self):
        a = [a_run("x", 1, True), a_run("y", 1, False), a_run("z", 1, True)]
        b = [a_run("y", 1, True, output_tokens=9), a_run("x", 1, True, output_tokens=None)]
        c = compare.paired(a, b)
        self.assertEqual((c["pairs"], c["unpaired"], c["a"]["passed"], c["b"]["passed"]), (2, 1, 1, 2))
        self.assertEqual((c["only_a_passed"], c["only_b_passed"]), ([], ["y"]))
        self.assertEqual(c["median_output_tokens_difference"], 4)
        self.assertIn("1 runs not known", compare.words(c, ["one", "two"]))
        self.assertIn("nothing to compare", compare.words(compare.paired(a, []), ["one", "two"]))

    def test_failed_edits_by_kind(self):
        def end(output, name="edit_file", is_error=True):
            return {"type": "tool_end", "name": name, "is_error": is_error, "output": output}
        said = [end("old_string was not found in a.rs."), end("old_string is in a.rs 3 times (lines 1, 2, 3): give more"),
                end("a.rs changed since you read it"), end("edits 1 and 2 overlap: join them"), end("who knows"),
                end("fine", is_error=False), end("was not found in", name="grep"), {"type": "text"}]
        self.assertEqual(compare.edit_failures(said), {
            "text not found": 1, "text in several places": 1, "changed since it was read": 1, "edits overlap": 1, "other": 1})

    def test_passed_tests_of_each_language(self):
        said = """test_a (test_x.T.test_a) ... ok
test_b (test_x.T.test_b) ... FAIL
test adds ... ok
test takes ... FAILED
--- PASS: TestOne (0.00s)
    --- PASS: TestOne/part (0.00s)
--- FAIL: TestTwo (0.00s)
ok 1 - a page in the middle
not ok 2 - another
ok 3 - left out # SKIP
ok  \tsample\t0.002s"""
        self.assertEqual(compare.passed_tests(said), {
            "test_a (test_x.T.test_a)", "adds", "TestOne", "TestOne/part", "a page in the middle"})


class ArmsTest(unittest.TestCase):
    def go(self, *args, windows=None):
        env = {"EVAL_MODEL": "pinned", "EVAL_BASE_URL": "http://127.0.0.1:9", "EVAL_API_KEY": "sk-secret-123"}
        said = io.StringIO()
        with tempfile.TemporaryDirectory() as out, mock.patch.dict(os.environ, env), contextlib.redirect_stdout(said):
            tasks = [x for t in PYTHON for x in ("--task", t)]
            code = run.main(["--suite", *tasks, "--out", out, "--agent-cmd",
                             f"{sys.executable} {os.path.join(HERE, 'fake_solver.py')}", *args])
            with open(os.path.join(out, "results.json"), encoding="utf-8") as f:
                doc = json.load(f)
            paths = [os.path.isfile(os.path.join(out, r["trajectory"])) for r in doc["runs"]]
        self.assertTrue(all(paths) and len({r["trajectory"] for r in doc["runs"]}) == len(paths))
        return code, doc, said.getvalue()

    def test_two_sets_of_settings_on_the_same_tasks_in_the_same_order(self):
        code, doc, said = self.go("--set-a", f"fake.solves={json.dumps(PYTHON[:1])}", "--set-a", "fake.tokens=30",
                                  "--set-b", f"fake.solves={json.dumps(PYTHON)}")
        self.assertEqual(code, 0)
        c = doc["comparisons"]["full"]
        self.assertEqual((c["a"]["passed"], c["b"]["passed"], c["tasks"]), (1, 3, 3))
        self.assertEqual(c["only_b_passed"], PYTHON[1:])
        self.assertEqual(c["a"]["edit_failures"], {"text not found": 2})
        self.assertEqual(c["median_output_tokens_difference"], -20)
        self.assertIn("Too small to decide", said)
        # The same tasks, turn about.
        self.assertEqual([(r["task"], r["arm"]) for r in doc["runs"]],
                         [(PYTHON[0], "a"), (PYTHON[0], "b"), (PYTHON[1], "b"), (PYTHON[1], "a"), (PYTHON[2], "a"), (PYTHON[2], "b")])

    def test_each_window_is_a_setting_of_both(self):
        _, doc, _ = self.go("--set-b", "fake.tokens=1", "--windows", "16384,full", "--task", PYTHON[0])
        self.assertEqual(list(doc["comparisons"]), ["16384", "full"])
        self.assertEqual(doc["comparisons"]["16384"]["pairs"], 3)

    def test_tests_changed_by_the_agent_do_not_count_and_what_it_broke_is_named(self):
        _, doc, said = self.go("--set-a", f"fake.solves={json.dumps(PYTHON)}", "--set-b", "fake.breaks=true")
        c = doc["comparisons"]["full"]
        self.assertEqual((c["a"]["tests_broken"], c["b"]["passed"]), (0, 0))
        self.assertGreater(c["b"]["tests_broken"], 0)
        self.assertIn("tests broken that passed before", said)

    def test_the_tests_are_put_back_in_the_folder_and_nowhere_else(self):
        with tempfile.TemporaryDirectory() as root:
            task, work, other = (os.path.join(root, d) for d in ("task", "work", "other"))
            for d in (os.path.join(task, "files", "tests"), work, other):
                os.makedirs(d)
            names = ["tests/a.py", "b.py"]
            for n in names:
                with open(os.path.join(task, "files", *n.split("/")), "w", encoding="utf-8") as f:
                    f.write("mine")
            try:
                os.symlink(other, os.path.join(work, "tests"), target_is_directory=True)
            except OSError:  # a machine that lets nobody make links
                with open(os.path.join(work, "tests"), "w", encoding="utf-8"):
                    pass
            os.makedirs(os.path.join(work, "b.py", "x"))
            run.put_tests_back({"dir": task, "keep": names}, work)
            self.assertEqual(os.listdir(other), [])
            for n in names:
                with open(os.path.join(work, *n.split("/")), encoding="utf-8") as f:
                    self.assertEqual(f.read(), "mine")

    def test_what_cannot_be_compared_is_refused(self):
        for args in (["--set-a", "novalue"], ["--compare", "x", "x"], ["--set-a", "k=1", "--set-b", "k=1"],
                     ["--set-a", "k=1", "--windows", "0"]):
            with self.assertRaises(SystemExit):
                run.main(args)
        with contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(run.main(["--windows", "16384"]), 2)
        self.assertEqual(run.pairs_of(["a=1", "b=true", "c=lines", 'd=["x"]', "e=x=y"]),
                         {"a": 1, "b": True, "c": "lines", "d": ["x"], "e": "x=y"})

    def test_the_agent_is_given_a_project_as_it_refuses_to_run_without_one(self):
        seen = []

        def fake(cmd, **k):
            seen.append((cmd, k.get("env")))
            return mock.Mock(returncode=0, stdout="", stderr="")
        a = mock.Mock(agent_cmd=None, image="python:x", binary="/b", base_url="u", model="m", api_key="k", max_turns=1,
                      max_seconds=1, benchmark=False)
        task = {"id": "t", "dir": self.id(), "instruction": "do", "check": "true", "passed_before": set()}
        for given, passed in (({}, "eval"), ({"EVAL_PROJECT": "p1"}, "p1")):
            seen.clear()
            with (tempfile.TemporaryDirectory() as out, mock.patch.object(run.subprocess, "run", fake),
                  mock.patch.object(run, "lay_out", lambda _: tempfile.mkdtemp()), mock.patch.dict(os.environ, given)):
                if not given:
                    os.environ.pop("EVAL_PROJECT", None)
                run.run_one(task, 1, a, {}, out)
            cmd, env = seen[0]
            self.assertIn("ARENA_PROJECT", cmd)
            self.assertEqual(env["ARENA_PROJECT"], passed)

    def test_the_check_keeps_its_container_with_no_network_and_its_own_image(self):
        seen = []

        def fake(cmd, **_):
            seen.append(cmd)
            return mock.Mock(returncode=0, stdout="", stderr="")
        with mock.patch.object(run.subprocess, "run", fake), mock.patch.dict(os.environ, {"EVAL_IMAGE_GO": "mine:1"}):
            a = mock.Mock(agent_cmd=None, image="python:x")
            for lang in ("go", "rust", "python"):
                run.check_task({"check": "true", "lang": lang}, "/w", "/h", a)
        self.assertTrue(all("--network" in c and c[c.index("--network") + 1] == "none" for c in seen))
        self.assertEqual([c[-4] for c in seen], ["mine:1", "rust:1-slim", "python:x"])


if __name__ == "__main__":
    unittest.main()
