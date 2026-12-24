import unittest

from schedule import busiest, clash, free, parse, shown


class ScheduleTest(unittest.TestCase):
    def test_times_of_day(self):
        self.assertEqual([parse("9:30"), parse("0:00"), parse("24:00"), parse("7")], [570, 0, 1440, 420])
        for wrong in ("24:01", "9:60", "-1:00"):
            with self.assertRaises(ValueError):
                parse(wrong)
        self.assertEqual([shown(570), shown(65)], ["9:30", "1:05"])

    def test_one_may_begin_as_the_other_ends(self):
        self.assertTrue(clash((60, 120), (90, 100)))
        self.assertTrue(clash((60, 120), (119, 130)))
        self.assertFalse(clash((60, 120), (120, 130)))
        self.assertFalse(clash((120, 130), (60, 120)))
        self.assertFalse(clash((60, 70), (120, 130)))

    def test_gaps_long_enough(self):
        meetings = [(600, 660), (540, 570), (610, 620)]
        self.assertEqual(free(meetings, 540, 700, 30), [(570, 600), (660, 700)])
        self.assertEqual(free(meetings, 540, 700, 31), [(660, 700)])
        self.assertEqual(free(meetings, 540, 700, 40), [(660, 700)])
        self.assertEqual(free([], 0, 10, 5), [(0, 10)])

    def test_the_most_at_one_time(self):
        self.assertEqual(busiest([(0, 10), (5, 15), (10, 20)]), 2)
        self.assertEqual(busiest([(0, 10), (1, 9), (2, 8)]), 3)
        self.assertEqual(busiest([]), 0)


if __name__ == "__main__":
    unittest.main()
