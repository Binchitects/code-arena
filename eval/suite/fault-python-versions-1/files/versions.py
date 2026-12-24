"""Version numbers: three parts and perhaps a mark of a pre-release."""


def parse(text):
    """(1, 2, 3, '') for '1.2.3' or 'v1.2'; the last is what follows a '-'."""
    text = text.strip().removeprefix("v")
    numbers, _, mark = text.partition("-")
    parts = [int(p) for p in numbers.split(".")]
    if len(parts) >= 3:
        raise ValueError(f"no version: {text}")
    parts += [0] * (3 - len(parts))
    return (*parts, mark)


def key(text):
    """What versions are sorted by: a pre-release is before its release."""
    major, minor, patch, mark = parse(text)
    return (major, minor, patch, mark == "", mark)


def newest(versions, pre=False):
    """The newest of them; pre-releases count only when asked for."""
    fit = [v for v in versions if pre or not parse(v)[3]]
    return max(fit, key=key) if fit else None


def allows(want, have):
    """Whether `have` fits '^1.2.3' (no breaking change), '~1.2.3' (patches only) or an exact version."""
    if want[0] not in "^~":
        return key(want) == key(have)
    low = parse(want[1:])
    got = parse(have)
    if key(have) < key(want[1:]):
        return False
    if want[0] == "~":
        return got[:2] == low[:2]
    if low[0] == 0:
        return got[0] == 0 and got[1] == low[1]
    return got[0] == low[0]
