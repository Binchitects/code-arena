"""What is in stock, and what an order takes of it."""


class Short(Exception):
    """More was asked for than there is."""

    def __init__(self, item, missing):
        super().__init__(f"{missing} of {item} are missing")
        self.item, self.missing = item, missing


class Inventory:
    def __init__(self, low=5):
        self.low = low
        self.stock = {}
        self.held = {}

    def add(self, item, count):
        if count <= 0:
            raise ValueError("nothing to add")
        self.stock[item] = self.stock.get(item, 0) + count

    def free(self, item):
        """What is in stock and held for nobody."""
        return self.stock.get(item, 0) - self.held.get(item, 0)

    def hold(self, order):
        """Holds every item of an order, or none of them."""
        for item, count in order.items():
            if self.free(item) < count:
                raise Short(item, count - self.free(item))
        for item, count in order.items():
            self.held[item] = self.held.get(item, 0) - count

    def ship(self, order):
        """Takes out what was held for an order."""
        for item, count in order.items():
            self.held[item] = self.held[item] - count
            self.stock[item] = self.stock[item] - count

    def running_low(self):
        return sorted(i for i, n in self.stock.items() if n <= self.low and n > 0)
