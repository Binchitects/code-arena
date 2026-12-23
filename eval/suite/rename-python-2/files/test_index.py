import unittest

from index import Index


class IndexTest(unittest.TestCase):
    def test_an_index_keeps_its_own_names(self):
        i = Index(["one", "two"])
        i.put_note("only")
        self.assertEqual(i.find_words("on"), ["one", "only"])


if __name__ == "__main__":
    unittest.main()
