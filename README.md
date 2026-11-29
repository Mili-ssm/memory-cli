# memory-cli

[![CI](https://github.com/Mili-ssm/memory-cli/actions/workflows/ci.yml/badge.svg)](https://github.com/Mili-ssm/memory-cli/actions/workflows/ci.yml)

The `mem` memory engine: a store of notes and lessons you search, curate and keep in git, plus the background commands that
settle, capture, corroborate, integrate, research and synthesize it. It is the engine of the
[Agent-Skills](https://github.com/Mili-ssm/Agent-Skills) `memory` plugin for Claude Code and Codex, and works from a terminal on its own.

## Status

Pre-release (`0.1.0.dev0`): not yet on PyPI. The plugin still bundles its own frozen copy of this engine until it switches to
this package.

## Requirements

| Need | Detail |
|---|---|
| [uv](https://docs.astral.sh/uv/) | installs the commands in an isolated environment |
| Python | 3.12 to 3.14 |
| OS | Linux or macOS (Windows is not supported yet) |
| git | the store keeps its history in git |

## Install

| From | Command |
|---|---|
| PyPI (planned) | `uv tool install memory-cli` |
| A checkout | `uv tool install .` |

## Commands

| Command | Does |
|---|---|
| `mem` | memory engine: search and read a store of notes, and write, curate and check it |
| `mem-auto` | one bounded curation run in the background |
| `mem-capture` | memory capture from session transcripts: `run`, `auto`, `sweep`, `exclude`, `ack` |
| `mem-corroborate` | a background pass that matches lessons by meaning and keeps one general record of each |
| `mem-integrate` | joins loose knowledge notes to the parts of syntheses with two cheap read-only sessions each |
| `mem-research` | answer a question from memory, then (by depth) check notes and the question against the web |
| `mem-settle` | one bounded settling run in the background |
| `mem-synthesize` | write syntheses for topics that have none, quietly, one headless session per step |

`<command> --help` lists the options. The background commands run a headless `claude` or `codex` session (`--runner`).

## Development

```sh
uv sync --group dev                       # pinned Ruff and basedpyright, pytest
uv tool install pre-commit && pre-commit install   # once per clone: commit checks lint and types, push runs the suite
uv run pytest tests -q -n auto            # full suite; `-m "not slow"` skips the tests that spawn processes
uv run ruff check . && uv run ruff format --check .
uv run basedpyright
uv build                                  # sdist, then the wheel from it
```

The repository carries its own tool configuration (`ruff.toml`, `pyrightconfig.json`, `tests/pytest.ini`, `.pre-commit-config.yaml`), so it works the same nested in an Agent-Skills checkout or on its own. The package is flat (`memory_cli/` at the root) so a fix ports one to one between this repository and the plugin's copy.

## License

MIT, see [LICENSE](LICENSE).
