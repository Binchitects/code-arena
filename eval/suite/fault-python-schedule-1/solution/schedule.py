"""Meetings in a day, in minutes since midnight."""

DAY = 24 * 60


def parse(text):
    """'9:30' as minutes since midnight."""
    hours, _, minutes = text.partition(":")
    at = int(hours) * 60 + int(minutes or 0)
    if at < 0 or at > DAY or int(minutes or 0) >= 60:
        raise ValueError(f"no time of day: {text}")
    return at


def shown(at):
    return f"{at // 60}:{at % 60:02d}"


def clash(a, b):
    """Whether two meetings (start, end) share a minute: one may begin as the other ends."""
    return a[0] < b[1] and b[0] < a[1]


def free(meetings, start, end, least):
    """The gaps of at least `least` minutes between `start` and `end`."""
    gaps = []
    at = start
    for begins, ends in sorted(meetings):
        if begins - at >= least:
            gaps.append((at, begins))
        at = max(at, ends)
    if end - at >= least:
        gaps.append((at, end))
    return gaps


def busiest(meetings):
    """The most meetings at one time."""
    most = now = 0
    marks = [(b, 1) for b, _ in meetings] + [(e, -1) for _, e in meetings]
    for _, step in sorted(marks):
        now = now + step
        most = max(most, now)
    return most
