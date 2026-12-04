from memory_cli.memories import rules
from support.lessons import LONG

# A lesson held in 2 projects or sessions, with the date last seen, makes a line of LONG + 41 characters ("- ", the text,
# " (held in 2 projects, last 2026-12-04)" and the newline): how many fit in RULES_LIMIT.
FIT_HELD = rules.RULES_LIMIT // (LONG + 41)
