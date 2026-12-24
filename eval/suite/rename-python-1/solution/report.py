"""What is said about a store."""
from store import notes_with


def count(store, word):
    return len(notes_with(store, word))


def line(store, word):
    found = notes_with(store, word)
    return f"{word}: {', '.join(found) or 'nowhere'}"
