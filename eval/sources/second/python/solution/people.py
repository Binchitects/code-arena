"""People by their address."""
from text import clean


class People:
    def __init__(self):
        self.names = {}

    def add(self, address, name):
        self.names[clean(address)] = name

    def find(self, address):
        return self.names.get(clean(address))


def shown(address):
    """An address as a person reads it."""
    return address.strip()
