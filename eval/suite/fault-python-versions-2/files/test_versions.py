import unittest

from versions import allows, key, newest, parse


class VersionsTest(unittest.TestCase):
    def test_parts(self):
        self.assertEqual(parse("v1.2"), (1, 2, 0, ""))
        self.assertEqual(parse("1.2.3-rc1"), (1, 2, 3, "rc1"))
        with self.assertRaises(ValueError):
            parse("1.2.3.4")

    def test_a_pre_release_is_before_its_release(self):
        order = ["1.0.0-a", "1.0.0-b", "1.0.0", "1.0.1", "1.10.0", "2.0.0"]
        self.assertEqual(sorted(reversed(order), key=key), order)
        self.assertEqual(newest(["1.0.0", "2.0.0-rc1"]), "1.0.0")
        self.assertEqual(newest(["1.0.0", "2.0.0-rc1"], pre=True), "2.0.0-rc1")
        self.assertIsNone(newest(["2.0.0-rc1"]))

    def test_what_a_range_allows(self):
        for want, have, fits in [
            ("^1.2.3", "1.2.3", True), ("^1.2.3", "1.9.0", True), ("^1.2.3", "2.0.0", False),
            ("^1.2.3", "1.2.2", False), ("^0.2.3", "0.2.9", True), ("^0.2.3", "0.3.0", False),
            ("^0.2.3", "1.2.3", False), ("~1.2.3", "1.2.9", True), ("~1.2.3", "1.3.0", False),
            ("1.2.3", "v1.2.3", True), ("1.2.3", "1.2.4", False),
        ]:
            self.assertEqual(allows(want, have), fits, (want, have))


if __name__ == "__main__":
    unittest.main()
