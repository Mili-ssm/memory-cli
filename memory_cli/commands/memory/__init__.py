"""The memory-lifecycle handlers (A5, ADR 0028), one module per command family; `mem` and `hooks` import their public names from here.

Modules:

`shared`: helpers several families use (the memory a command names, the parent and child project checks, the reason and the end of a memory, the writable store, `register_project`)
`remember`: `remember`
`marks`: `confirm` (and `observe`), `refute` and `forget`
`pairs`: `triage`, `supersede`, `merge` and `distinct`
`edit`: `memory edit`
`moves`: `restore`, `move` and `promote`
`listing`: `memories` and `rules`
`settle`: `settle`
"""

from memory_cli.commands.memory.edit import cmd_memory
from memory_cli.commands.memory.listing import add_memories_arguments, cmd_memories, cmd_rules
from memory_cli.commands.memory.marks import (
    cmd_confirm,
    cmd_forget,
    cmd_refute,
    parser_add_memory_marks,
)
from memory_cli.commands.memory.moves import cmd_move, cmd_promote, cmd_restore, parser_add_move
from memory_cli.commands.memory.pairs import cmd_distinct, cmd_merge, cmd_supersede, cmd_triage
from memory_cli.commands.memory.remember import cmd_remember, parser_add_remember
from memory_cli.commands.memory.settle import cmd_settle
from memory_cli.commands.memory.shared import register_project

__all__ = [
    "add_memories_arguments",
    "cmd_confirm",
    "cmd_distinct",
    "cmd_forget",
    "cmd_memories",
    "cmd_memory",
    "cmd_merge",
    "cmd_move",
    "cmd_promote",
    "cmd_refute",
    "cmd_remember",
    "cmd_restore",
    "cmd_rules",
    "cmd_settle",
    "cmd_supersede",
    "cmd_triage",
    "parser_add_memory_marks",
    "parser_add_move",
    "parser_add_remember",
    "register_project",
]
