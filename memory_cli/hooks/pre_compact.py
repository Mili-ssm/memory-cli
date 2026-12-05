"""PreCompact `pre-compact`: the port of the plugin's `pre-compact.sh`.

On Claude it prints the handoff instruction for the summary (`handoff.INSTRUCTION`, the one text the bash heredoc
repeated); on Codex nothing, as Codex ignores a PreCompact hook's output. Then, with the option `auto_capture` exactly
`true`, it starts `mem-capture auto --trigger pre-compact [--claude PATH]` detached with the hook's input on its
standard input. Takes input that is not JSON (`registry.RAW_INPUT`): the bash never parsed it."""

from __future__ import annotations

import os
import sys
from typing import TYPE_CHECKING

from memory_cli.hooks import options
from memory_cli.hooks.find_claude import find_claude
from memory_cli.session import handoff

if TYPE_CHECKING:
    from memory_cli.hooks.input import HookInput


def handle(hook: HookInput) -> int:
    options.apply_host_options(hook.host)
    if hook.host != "codex":
        sys.stdout.write(handoff.INSTRUCTION + "\n")
    if os.environ.get(options.AUTO_CAPTURE) == "true":  # find_claude only when a capture will start
        options.start_capture(
            "pre-compact", hook.raw, find_claude(os.environ), options.runner_env()
        )
    return 0
