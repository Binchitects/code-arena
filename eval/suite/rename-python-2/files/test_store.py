import unittest

import report
from seed import seeded
from store import find_words


class StoreTest(unittest.TestCase):
    def test_names_by_word(self):
        self.assertEqual(find_words(seeded(), "green"), ["a", "b"])
        self.assertEqual(report.count(seeded(), "red"), 1)

    def test_said(self):
        s = seeded()
        s.save_note("c", "blue")
        self.assertEqual(report.line(s, "blue"), "blue: b, c")
        self.assertEqual(report.line(s, "pink"), "pink: nowhere")


if __name__ == "__main__":
    unittest.main()
