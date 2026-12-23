"""Small things done to text."""


def clean(address):
    """An address with no space around it, in lower case."""
    return address.strip().lower()
