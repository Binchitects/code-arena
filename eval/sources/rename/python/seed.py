"""A store with something in it."""
from store import Store


def seeded():
    s = Store()
    s.put_note("a", "red green")
    s.put_note("b", "green blue")
    return s
