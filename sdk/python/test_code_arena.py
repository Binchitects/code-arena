"""The Python client against a stand-in for the program: python3 -m unittest discover -s sdk/python"""

import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

import code_arena
from code_arena import Notice, Session, Start, StepEnd, Text, Thinking, ToolEnd, ToolStart, Waiting, start

HERE = Path(__file__).resolve().parent


# The stand-in is started as a program is, by its first line, which Windows does not read.
@unittest.skipIf(sys.platform == "win32", "the stand-in is a script")
class Runs(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.dir = tempfile.TemporaryDirectory()
        cls.program = Path(cls.dir.name) / "code-arena"
        # Written by a process of its own: one that this process still had open to write could not be started.
        subprocess.run(["cp", str(HERE / "stand_in.py"), str(cls.program)], check=True)
        subprocess.run(["chmod", "755", str(cls.program)], check=True)

    @classmethod
    def tearDownClass(cls):
        cls.dir.cleanup()

    def start(self, part="answers", prompt="hi", **options):
        return start(prompt, program=self.program, env={"STAND_IN": part}, **options)

    def test_the_lines_are_events_and_what_is_not_known_is_passed_over(self):
        run = self.start()
        self.assertEqual(
            list(run),
            [
                Start("s-1", "qwen", "standalone", 1),
                Thinking("Hm."),
                ToolStart("c1", "read_file", "a.txt"),
                ToolEnd("c1", "read_file", "a.txt", False, "sal\u00e2m \u2028 \u4f60", 2),
                Notice("said"),
                Text("It says sal\u00e2m."),
                StepEnd(),
            ],
        )
        end = run.wait()
        self.assertTrue(end.ok)
        self.assertEqual((end.code, end.exit_reason, end.result), (0, "completed", "It says sal\u00e2m."))
        self.assertEqual((end.session, end.model, end.steps, end.tool_calls), ("s-1", "qwen", 2, 1))
        self.assertEqual((end.cost, end.currency, end.usage["input_tokens"]), (0.5, "$", 9))
        self.assertIs(run.wait(), end)
        self.assertIn("a hint for a person", run.stderr)

    def test_the_prompt_and_the_options_reach_the_program_as_they_are(self):
        prompt = "--help; $(touch x) `id` \"quoted\"\n\u4f60"
        model = "a b; echo $HOME"
        with tempfile.TemporaryDirectory() as folder:
            end = self.start(
                prompt=prompt, folder=folder, mode="plan", model=model, add_dirs=["--x"], only_tools=["read_file", "grep"],
                max_seconds=9, max_turns=2, max_cost="0.5", fork=True, thinking="off", goal="it works",
            ).wait()
            given = end.raw["given"]
            self.assertEqual(given["prompt"], prompt)
            self.assertEqual(
                given["args"],
                ["-p", "-", "--output=stream-json", f"--cd={folder}", "--add-dir=--x", "--mode=plan", f"--model={model}",
                 "--thinking=off", "--fork-session", "--goal=it works", "--only-tools=read_file,grep", "--max-turns=2",
                 "--max-seconds=9", "--max-cost=0.5"],
            )

    def test_a_session_goes_on_from_run_to_run(self):
        talk = Session(program=self.program, env={"STAND_IN": "answers"}, mode="plan")
        self.assertIsNone(talk.id)
        first = talk.start("one").wait()
        self.assertFalse([a for a in first.raw["given"]["args"] if a.startswith("--resume")])
        self.assertEqual(talk.id, "s-1")
        second = talk.start("two", mode="auto-edit").wait().raw["given"]["args"]
        self.assertIn("--resume=s-1", second)
        self.assertIn("--mode=auto-edit", second)
        kept = Session("s-9", program=self.program, env={"STAND_IN": "answers"})
        self.assertEqual(kept.start("three").wait().session, "s-9")

    def test_one_run_of_a_session_at_a_time(self):
        talk = Session(program=self.program, env={"STAND_IN": "slow"})
        with talk.start("one") as run:
            next(iter(run))
            with self.assertRaises(code_arena.CodeArenaError):
                talk.start("two")

    def test_a_call_that_waits_for_a_person_can_be_allowed_once(self):
        end = self.start("waits").wait()
        self.assertEqual((end.code, end.exit_reason), (3, "needs_decision"))
        self.assertEqual(end.needs_decision, [Waiting("run_shell", "make all\nmake test", "Run it?")])
        given = self.start(resume=end.session, allow_once=end.needs_decision[0]).wait().raw["given"]
        self.assertIn("--allow-once=run_shell make all\nmake test", given["args"])

    def test_a_run_is_stopped_and_says_so(self):
        run = self.start("slow")
        for event in run:
            if event == Text("working"):
                run.stop()
        end = run.wait()
        self.assertEqual((end.exit_reason, end.code, end.session), ("stopped", 143, "s-1"))

    def test_a_run_that_does_not_stop_when_it_is_asked_is_ended(self):
        run = self.start("stubborn")
        for event in run:
            if event == Text("working"):
                run.stop(grace=0.2)
        self.assertEqual(run.wait().exit_reason, "stopped")

    def test_leaving_the_block_stops_the_run(self):
        with self.start("slow") as run:
            next(iter(run))
        self.assertIsNotNone(run._process.poll())

    def test_a_run_that_said_its_result_is_not_stopped_when_the_block_is_left(self):
        with self.start("tidies") as run:
            for _ in run:
                pass
        self.assertEqual((run.wait().exit_reason, run.wait().code), ("completed", 0))

    def test_a_run_that_failed_by_itself_is_not_said_to_be_stopped(self):
        with self.start("wrong") as run:
            run._process.wait()
        self.assertEqual((run.wait().exit_reason, run.wait().code), ("error", 2))
        end = self.start("crashes").wait()
        self.assertEqual((end.exit_reason, end.code), ("error", -6))
        self.assertIn("overflowed its stack", end.result)

    def test_a_session_goes_on_though_nobody_read_the_run_before(self):
        talk = Session(program=self.program, env={"STAND_IN": "answers"})
        talk.start("one")._process.wait()
        self.assertIn("--resume=s-1", talk.start("two").wait().raw["given"]["args"])

    def test_one_folder_given_alone_is_that_folder(self):
        args = self.start(add_dirs="/work/shop").wait().raw["given"]["args"]
        self.assertEqual([a for a in args if a.startswith("--add-dir")], ["--add-dir=/work/shop"])

    def test_a_prompt_with_half_a_character_is_sent_with_the_rest_of_it(self):
        self.assertEqual(self.start(prompt="a \ud83d b").wait().raw["given"]["prompt"], "a ? b")

    def test_what_ends_it_early_is_said(self):
        end = self.start("late").wait()
        self.assertEqual((end.exit_reason, end.code, end.session), ("max_seconds", 4, "s-1"))
        end = self.start("unsigned").wait()
        self.assertEqual((end.exit_reason, end.code, end.result, end.session), ("error", 1, "not signed in", None))
        end = self.start("wrong").wait()
        self.assertEqual((end.exit_reason, end.code), ("error", 2))
        self.assertIn("unexpected argument", end.result)

    def test_a_prompt_that_nobody_reads_does_not_hold_it_up(self):
        self.assertTrue(self.start("deaf", prompt="x" * 1_000_000).wait().ok)

    def test_much_on_both_outputs_is_read_and_the_loop_may_be_left(self):
        run = self.start("loud")
        for _ in run:
            break
        time.sleep(0.2)
        self.assertTrue(run.wait().ok)
        self.assertLessEqual(len(run.stderr), 64 * 1024)

    def test_a_program_left_behind_does_not_hold_up_the_end(self):
        began = time.monotonic()
        self.assertEqual(self.start("outlived").wait().exit_reason, "error")
        self.assertLess(time.monotonic() - began, 25)

    def test_a_later_format_is_refused_and_one_without_a_number_is_read(self):
        run = self.start("later")
        with self.assertRaises(code_arena.UnknownFormat):
            run.wait()
        self.assertIsNotNone(run._process.poll())
        run = self.start("old")
        self.assertIsNone(next(iter(run)).format)
        self.assertTrue(run.wait().ok)

    def test_the_program_is_the_one_given_then_the_variables_then_the_one_on_the_path(self):
        here, other = str(self.program), str(HERE / "stand_in.py")
        env = {"CODE_ARENA_PROGRAM": other, "PATH": self.dir.name}
        self.assertEqual(code_arena.find_program(here, env), here)
        self.assertEqual(code_arena.find_program(None, env), other)
        self.assertEqual(code_arena.find_program(None, {"PATH": f"relative{os.pathsep}{self.dir.name}"}), here)
        for program, around in [("/no/such", env), (None, {"PATH": ""}), (None, {"CODE_ARENA_PROGRAM": "/no/such"})]:
            with self.assertRaises(code_arena.NotFound):
                code_arena.find_program(program, around)
        was = os.getcwd()
        os.chdir(self.dir.name)
        try:
            with self.assertRaises(code_arena.NotFound):
                code_arena.find_program(None, {"PATH": f".{os.pathsep}"})
        finally:
            os.chdir(was)


if __name__ == "__main__":
    unittest.main()
