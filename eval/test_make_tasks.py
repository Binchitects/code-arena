"""Tests for eval/make_tasks.py: the same seed gives the same tasks, the suite is what it writes, and every task's check
fails before its fix and passes with it, where the language's tools are on this machine."""
import contextlib
import io
import os
import sys
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import make_tasks  # noqa: E402


class MakeTasksTest(unittest.TestCase):
    def test_the_same_seed_gives_the_same_tasks(self):
        self.assertEqual(make_tasks.make(7), make_tasks.make(7))
        self.assertNotEqual(make_tasks.make(7), make_tasks.make(8))

    def test_there_are_as_many_as_were_asked_for_and_of_every_kind(self):
        tasks = make_tasks.make()
        self.assertTrue(40 <= len(tasks) <= 60, len(tasks))
        self.assertEqual(len({t["id"] for t in tasks}), len(tasks))
        for lang in make_tasks.LANGS:
            self.assertEqual({t["kind"] for t in tasks if t["lang"] == lang}, {"fault", "rename", "second"}, lang)

    def test_the_suite_is_what_the_generator_writes(self):
        with tempfile.TemporaryDirectory() as d:
            make_tasks.write(make_tasks.make(), d)
            self.assertEqual(make_tasks.folder(d), make_tasks.folder(os.path.join(HERE, "suite")),
                             "run python3 eval/make_tasks.py")

    def test_a_fault_is_one_line_of_code_and_the_fix_is_not_given_away(self):
        for t in make_tasks.make():
            for path in t["solution"]:
                self.assertNotIn(path, t["keep"], t["id"])
            if t["kind"] == "fault":
                (code, right), = t["solution"].items()
                pairs = zip(t["files"][code].split("\n"), right.split("\n"), strict=True)
                self.assertEqual(sum(a != b for a, b in pairs), 1, t["id"])
                self.assertNotIn(t["note"], t["instruction"])

    def test_no_fault_is_put_into_a_comment_or_a_text(self):
        for lang, name in make_tasks.sources():
            _, code, _ = make_tasks.program(lang, name)
            files = make_tasks.program(lang, name)[0]
            lines = files[code].split("\n")
            for what, n, _ in make_tasks.faults(lang, name):
                self.assertFalse(lines[n - 1].strip().startswith(("//", "#", "/*", '"""')), what)

    def test_a_folder_with_something_else_in_it_is_left_alone(self):
        with tempfile.TemporaryDirectory() as d:
            with open(os.path.join(d, "mine.txt"), "w", encoding="utf-8") as f:
                f.write("mine")
            with self.assertRaises(SystemExit):
                make_tasks.write(make_tasks.make(), d)
            self.assertEqual(os.listdir(d), ["mine.txt"])

    def test_every_check_fails_before_the_fix_and_passes_with_it(self):
        said = io.StringIO()
        with contextlib.redirect_stdout(said):
            good, bad, unknown = make_tasks.prove(make_tasks.make())
        self.assertEqual(bad, {})
        self.assertEqual(len(good) + len(unknown), len(make_tasks.make()))
        # What could not be proven here is said, and is not counted as proven.
        print(f"\n{len(good)} tasks proven, {len(unknown)} not proven for want of tools\n{said.getvalue()}", file=sys.stderr)


if __name__ == "__main__":
    unittest.main()
