"""The fixed rules text that opens a session: `mem session-index` prints it, and `mem hook session-index` prints it
when the index does not answer (the plugin's session-index.sh carried a copy; tests/hooks keep them equal). Light on
purpose: the hook imports it without the command modules."""

INDEX_HEAD = "memory: the mem command searches notes and memories (skill: memory)."
INDEX_RULES = (
    INDEX_HEAD + "\n"
    '- Before you act on this project, change something or research a topic: mem search "<topic in English>". '
    "It returns decisions, constraints and pitfalls recorded earlier that the files do not show.\n"
    "- To remember: preferences and personal matters -> auto memory; what a later session would need (a decision, "
    "constraint, pitfall or finding) -> mem remember, in English, with --global if it holds in any project and names "
    "no business; the project's current situation -> both."
)
# Codex has no auto memory (a Claude Code feature) and no memory:* subagents: its variants of the lines above.
INDEX_RULES_CODEX = INDEX_RULES.replace(
    "preferences and personal matters -> auto memory; what", "what"
).replace(
    "; the project's current situation -> both.",
    "; the project's current situation -> mem remember too.",
)
# Only a project with a live state memory has written state for the status checker to read (ADR 0030).
STATUS_LINE = (
    "- Resuming earlier work, or asked where things stand: dispatch memory:memory-status-checker "
    "before reading plans or the backlog yourself."
)
STATUS_LINE_CODEX = (
    "- Resuming earlier work, or asked where things stand: read the project's state memories with "
    "`mem memories --kind state` before reading plans or the backlog yourself."
)
