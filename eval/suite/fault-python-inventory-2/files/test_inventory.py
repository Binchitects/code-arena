import unittest

from inventory import Inventory, Short


class InventoryTest(unittest.TestCase):
    def setUp(self):
        self.i = Inventory()
        self.i.add("bolt", 10)
        self.i.add("nut", 4)

    def test_adding(self):
        self.i.add("bolt", 1)
        self.assertEqual((self.i.free("bolt"), self.i.free("gear")), (11, 0))
        for count in (0, -1):
            with self.assertRaises(ValueError):
                self.i.add("bolt", count)

    def test_an_order_is_held_whole_or_not_at_all(self):
        self.i.hold({"bolt": 3, "nut": 4})
        self.assertEqual((self.i.free("bolt"), self.i.free("nut")), (7, 0))
        with self.assertRaises(Short) as short:
            self.i.hold({"bolt": 2, "nut": 3})
        self.assertEqual((short.exception.item, short.exception.missing), ("nut", 3))
        self.assertEqual(self.i.free("bolt"), 7)
        self.i.hold({"bolt": 1})
        self.assertEqual(self.i.free("bolt"), 6)

    def test_shipping_takes_it_out(self):
        self.i.hold({"bolt": 5})
        self.i.ship({"bolt": 5})
        self.assertEqual((self.i.stock["bolt"], self.i.held["bolt"], self.i.free("bolt")), (5, 0, 5))

    def test_what_runs_low(self):
        self.i.add("gear", 5)
        self.i.hold({"nut": 4})
        self.assertEqual(self.i.running_low(), ["gear", "nut"])
        self.i.ship({"nut": 4})
        self.assertEqual(self.i.running_low(), ["gear"])


if __name__ == "__main__":
    unittest.main()
