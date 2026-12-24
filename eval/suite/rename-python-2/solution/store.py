"""Notes kept by their name."""


class Store:
    def __init__(self):
        self.notes = {}

    def save_note(self, name, text):
        self.notes[name] = text


def find_words(store, word):
    """The names of the notes that have a word."""
    return sorted(n for n, text in store.notes.items() if word in text.split())
