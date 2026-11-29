"""Entry of `bin/mem-research`: the command line lives in `research.pipeline`."""

import sys

from memory_cli.research import pipeline


def main(argv: list[str] | None = None) -> int:
    return pipeline.main(sys.argv[1:] if argv is None else argv)
