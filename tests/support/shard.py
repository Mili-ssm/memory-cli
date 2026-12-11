"""Splits the suite across CI jobs: `PYTEST_SHARD=k/N` keeps only the test files assigned to shard k of N.

Whole files, not node ids: a module-scoped fixture (the built binary, a fake install) is then built in one shard only.
Files are assigned greedily, heaviest first, to the lightest shard (longest-processing-time), so a few slow files do not
pile up. Weights are seconds of test time (setup + call + teardown) per file, measured on Linux with
`pytest tests -n 6 --durations=0 --ignore=tests/packaging` (2026-12-11); Windows and macOS are slower mostly from process
spawns, which these files also dominate. Only files of 15 s or more are listed, a file not listed weighs `DEFAULT_WEIGHT`.
Refresh: rerun that command, sum the lines of each file, and replace the table; a stale table only unbalances the shards,
it never drops a test (`tests/support/test_shard.py` checks every file lands in exactly one shard)."""

SHARD_VARIABLE = "PYTEST_SHARD"
DEFAULT_WEIGHT = 3  # the unlisted files average 2.6 s

# path relative to the tests folder -> seconds
WEIGHTS: dict[str, int] = {
    "parity/test_check_cli.py": 29,
    "parity/test_compact_log_cli.py": 17,
    "parity/test_confirm_cli.py": 113,
    "parity/test_distinct_cli.py": 16,
    "parity/test_due_counts.py": 16,
    "parity/test_forget_cli.py": 66,
    "parity/test_history_commit_cli.py": 46,
    "parity/test_hook_session_index_cli.py": 42,
    "parity/test_hook_start_cli.py": 24,
    "parity/test_memories_cli.py": 18,
    "parity/test_memory_edit_cli.py": 42,
    "parity/test_merge_cli.py": 17,
    "parity/test_move_cli.py": 18,
    "parity/test_new_cli.py": 26,
    "parity/test_preflight_cli.py": 317,
    "parity/test_project_synthesis_add_cli.py": 36,
    "parity/test_protocol_diagnostics_cli.py": 24,
    "parity/test_remember_cli.py": 106,
    "parity/test_remember_text.py": 45,
    "parity/test_rename_cli.py": 22,
    "parity/test_review_cli.py": 18,
    "parity/test_rules_cli.py": 45,
    "parity/test_sandbox_cli.py": 100,
    "parity/test_sandbox_scope_cli.py": 54,
    "parity/test_scan.py": 189,
    "parity/test_search_cli.py": 132,
    "parity/test_search_memories.py": 19,
    "parity/test_search_more_cli.py": 22,
    "parity/test_session_index_cli.py": 83,
    "parity/test_settle_apply_cli.py": 24,
    "parity/test_settle_pending_cli.py": 23,
    "parity/test_settle_read_cli.py": 53,
    "parity/test_settle_run_cli.py": 60,
    "parity/test_settle_undo_cli.py": 20,
    "parity/test_show_memory_cli.py": 25,
    "parity/test_supersede_cli.py": 16,
    "parity/test_synthesis_add_cli.py": 61,
    "parity/test_synthesis_integrate_candidates_cli.py": 20,
    "parity/test_synthesis_integrate_cli.py": 19,
    "parity/test_synthesis_new_cli.py": 21,
    "parity/test_synthesis_split_apply_cli.py": 24,
    "parity/test_terms_cli.py": 29,
    "parity/test_triage_cli.py": 20,
    "parity/test_update_records.py": 20,
    "parity/test_write_lock_cross.py": 15,
}


def parse(spec: str) -> tuple[int, int]:
    """`"2/3"` -> (2, 3); a malformed or out-of-range spec raises ValueError."""
    index, _, count = spec.partition("/")
    k, n = int(index), int(count)
    if not 1 <= k <= n:
        raise ValueError(f"{SHARD_VARIABLE} must be k/N with 1 <= k <= N, got {spec!r}")
    return k, n


def assign(files: set[str], count: int, weights: dict[str, int] = WEIGHTS) -> dict[str, int]:
    """File -> shard number (1-based), deterministic for the same set of files."""
    loads = [0] * count
    shard_of: dict[str, int] = {}
    for name in sorted(files, key=lambda f: (-weights.get(f, DEFAULT_WEIGHT), f)):
        lightest = min(range(count), key=lambda i: (loads[i], i))
        loads[lightest] += weights.get(name, DEFAULT_WEIGHT)
        shard_of[name] = lightest + 1
    return shard_of
