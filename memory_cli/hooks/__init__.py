"""`mem hook <event>`: the plugin hooks as engine commands, so they run on native Windows (no bash).

`registry`: the handlers by event name (the plugin's hook name, not the host's event name) and the list `mem protocol` prints
`input`: what a handler receives: the host, the stdin JSON read under a deadline, the project folder
`dispatch`: runs one event; it never breaks the host session (exit 0 and one stderr line on any failure)

Light on purpose: `mem hook` must start without the heavy command modules (`memory_cli.launcher` routes it before `mem` loads).
Imports stdlib and `core` only.
"""
