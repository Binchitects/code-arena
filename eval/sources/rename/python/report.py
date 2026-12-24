"""What is said about a store."""
from store import find_words


def count(store, word):
    return len(find_words(store, word))


def line(store, word):
    found = find_words(store, word)
    return f"{word}: {', '.join(found) or 'nowhere'}"
