"""snap, a small version control system."""
from .errors import SnapError
from .repo import Repo

__all__ = ["Repo", "SnapError"]
