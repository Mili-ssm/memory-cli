"""What a store keeps out of git: the folder names `.gitignore` lists and the size above which a file is never staged."""

# `.gitignore` entries; hidden ones (`.sources/`) are skipped as hidden by a walk that skips every hidden name.
UNTRACKED_DIRS = frozenset({
    "__pycache__",
    ".venv",
    "target",
    "node_modules",
})
LOCAL_DIRS = UNTRACKED_DIRS | {
    ".pytest_cache",
    ".sources",
    ".playwright-mcp",
}  # every folder name .gitignore keeps out of git
MAX_FILE_BYTES = 5 * 1024 * 1024
