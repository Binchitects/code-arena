"""Tally, a small scripting language."""
from .check import check
from .interp import run
from .lexer import LexError
from .parser import ParseError
from .values import TallyError

__all__ = ["run", "check", "LexError", "ParseError", "TallyError"]
