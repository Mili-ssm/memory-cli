from memory_cli.memories import rules
from support.lessons import LONG

# A lesson held in 2 projects or sessions makes a line of LONG + 24 characters: how many fit in RULES_LIMIT.
FIT_HELD = rules.RULES_LIMIT // (LONG + 24)
