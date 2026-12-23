"""An index of its own, with names of its own."""


class Index:
    def __init__(self, words):
        self.words = words

    def find_words(self, start):
        return [w for w in self.words if w.startswith(start)]

    def put_note(self, word):
        self.words.append(word)
