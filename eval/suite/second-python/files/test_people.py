import unittest

from people import People, shown


class PeopleTest(unittest.TestCase):
    def test_an_address_is_found_in_any_case(self):
        p = People()
        p.add("Ann@Example.org ", "Ann")
        self.assertEqual(p.find("ann@example.ORG"), "Ann")
        self.assertIsNone(p.find("bob@example.org"))

    def test_an_address_is_shown_as_it_was_typed(self):
        self.assertEqual(shown("  Ann@Example.org "), "Ann@Example.org")


if __name__ == "__main__":
    unittest.main()
