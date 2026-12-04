"""PreCompact `pre-compact`: the port of the plugin's `pre-compact.sh`.

On Claude it prints the handoff instruction for the summary (`handoff.INSTRUCTION`, the one text the bash heredoc
repeated); on Codex nothing, as Codex ignores a PreCompact hook's output. Then, with the option `auto_capture` exactly
`true`, it starts `mem-capture auto --trigger pre-compact [--claude PATH]` detached with the hook's input on its
standard input. Takes input that is not JSON (`registry.RAW_INPUT`): the bash never parsed it."""

from __future__ import annotations

import os
import sys
from typing import TYPE_CHECKING

from memory_cli.hooks import codex_options, detached
from memory_cli.hooks.find_claude import find_claude
from memory_cli.session import handoff

if TYPE_CHECKING:
    from memory_cli.hooks.input import HookInput

AUTO_CAPTURE = "CLAUDE_PLUGIN_OPTION_AUTO_CAPTURE"
RUNNER = "CLAUDE_PLUGIN_OPTION_RUNNER"


def handle(hook: HookInput) -> int:
    if hook.host == "codex":
        os.environ["MEM_HOST"] = "codex"
        os.environ.update(codex_options.codex_options(os.environ))
    else:
        sys.stdout.write(handoff.INSTRUCTION + "\n")
    if os.environ.get(AUTO_CAPTURE) == "true":
        command = ["auto", "--trigger", "pre-compact"]
        if claude := find_claude(os.environ):
            command += ["--claude", claude]
        # the bash read the input into a variable (trailing newlines dropped) and fed it back with one newline
        detached.start(
            "mem-capture",
            command,
            hook.raw.rstrip("\n") + "\n",
            {**os.environ, "MEM_RUNNER_OPTION": os.environ.get(RUNNER, "")},
        )
    return 0
