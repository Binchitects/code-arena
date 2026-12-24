"""A store with something in it."""
from store import Store


def seeded():
    s = Store()
    s.save_note("a", "red green")
    s.save_note("b", "green blue")
    return s
