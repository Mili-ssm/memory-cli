"""The store and memories a hook hands to `mem`: ports of `plugins/memory/tests/hooks/test_hooks_store_env.py`
(the cases that name a helper or the `session-env.sh` record rules; each test is named after the plugin test it mirrors)."""

import os
import sys

import pytest
from memory_cli.hooks import hook_record, store_env


def _env(tmp_path, **extra):
    return {
        "HOME": str(tmp_path / "home"),
        "XDG_DATA_HOME": str(tmp_path / "share"),
        "XDG_CONFIG_HOME": str(tmp_path / "cfg"),
        **extra,
    }


def _default_store(tmp_path, marked):
    store = tmp_path / "share" / "agent-memory" / "store"
    store.mkdir(parents=True)
    if marked:
        (store / "mem-store.yaml").write_text("", encoding="utf-8")
    return store


def _cfg(tmp_path):
    cfg = tmp_path / "cfg" / "agent-memory"
    cfg.mkdir(parents=True, exist_ok=True)
    return cfg


def _sync(tmp_path, store=None, memories=None):
    """What the SessionStart hook does to the two config files for the given options; returns what it exports."""
    env = _env(tmp_path)
    return [
        hook_record.sync_option_file(env, "store", store or "", "MEM_STORE"),
        hook_record.sync_option_file(env, "memories", memories or "", "MEM_MEMORIES"),
    ]


def test_the_option_is_handed_to_mem(tmp_path):
    env = _env(
        tmp_path, CLAUDE_PLUGIN_OPTION_STORE="/a path/store", CLAUDE_PLUGIN_OPTION_MEMORIES="/m"
    )
    assert store_env.store_env(env) == {"MEM_STORE": "/a path/store", "MEM_MEMORIES": "/m"}


def test_no_option_uses_a_marked_default_store(tmp_path):
    store = _default_store(tmp_path, marked=True)
    assert store_env.store_env(_env(tmp_path)) == {"MEM_STORE": str(store)}


def test_no_option_ignores_an_unmarked_default_folder(tmp_path):
    _default_store(tmp_path, marked=False)
    assert store_env.store_env(_env(tmp_path)) == {}


def test_no_home_finds_no_default_store(tmp_path):
    assert store_env.store_env({}) == {}
    assert not store_env.default_store_dir({})


def test_a_config_file_store_beats_the_default(tmp_path):
    (_cfg(tmp_path) / "store").write_text("/from/file\n", encoding="utf-8")
    _default_store(tmp_path, marked=True)
    assert store_env.store_env(_env(tmp_path)) == {"MEM_STORE": "/from/file"}


def test_the_option_beats_the_config_file(tmp_path):
    (_cfg(tmp_path) / "store").write_text("/from/file\n", encoding="utf-8")
    assert store_env.store_env(_env(tmp_path, CLAUDE_PLUGIN_OPTION_STORE="/opt")) == {
        "MEM_STORE": "/opt"
    }


@pytest.mark.parametrize(
    ("text", "expected"),
    [("  /s \t\nignored\n", "/s"), ("", ""), ("\n/second\n", "")],
)
def test_the_config_file_names_its_first_line_stripped(tmp_path, text, expected):
    (_cfg(tmp_path) / "store").write_text(text, encoding="utf-8")
    assert store_env.config_store(_env(tmp_path)) == expected


def test_an_empty_option_counts_as_unset(tmp_path):
    store = _default_store(tmp_path, marked=True)
    env = _env(tmp_path, CLAUDE_PLUGIN_OPTION_STORE="", CLAUDE_PLUGIN_OPTION_MEMORIES="")
    assert store_env.store_env(env) == {"MEM_STORE": str(store)}


def test_session_env_option_cleared_keeps_a_file_it_has_no_record_of(tmp_path):
    cfg = _cfg(tmp_path)
    (cfg / "store").write_text("/old\n", encoding="utf-8")
    assert _sync(tmp_path) == [None, None]
    assert (cfg / "store").read_text(encoding="utf-8") == "/old\n"
    assert store_env.store_env(_env(tmp_path)) == {
        "MEM_STORE": "/old"
    }  # the kept file names the store


def test_session_env_keeps_a_hand_written_store_file(tmp_path):
    cfg = _cfg(tmp_path)
    (cfg / "store").write_text("/by/hand\n", encoding="utf-8")
    _default_store(tmp_path, marked=True)
    assert _sync(tmp_path) == [None, None]
    assert (cfg / "store").read_text(encoding="utf-8") == "/by/hand\n"
    assert store_env.store_env(_env(tmp_path)) == {
        "MEM_STORE": "/by/hand"
    }  # the file beats the default


def test_session_env_removes_the_file_it_wrote_when_the_option_is_cleared(tmp_path):
    cfg = _cfg(tmp_path)
    _sync(tmp_path, store="/opt")
    assert (cfg / "store.hook").read_text(encoding="utf-8") == "/opt\n"
    _sync(tmp_path)
    assert not (cfg / "store").exists()
    assert not (cfg / "store.hook").exists()
    assert store_env.store_env(_env(tmp_path)) == {}


def test_session_env_clearing_the_option_removes_a_stale_record_only(tmp_path):
    cfg = _cfg(tmp_path)
    (cfg / "store").write_text("/by/hand\n", encoding="utf-8")
    (cfg / "store.hook").write_text("/opt\n", encoding="utf-8")
    _sync(tmp_path)
    assert (cfg / "store").read_text(encoding="utf-8") == "/by/hand\n"
    assert not (cfg / "store.hook").exists()


def test_session_env_option_set_keeps_a_different_hand_written_file(tmp_path):
    cfg = _cfg(tmp_path)
    (cfg / "store").write_text("/by/hand\n", encoding="utf-8")
    assert _sync(tmp_path, store="/opt")[0] == (
        "MEM_STORE",
        "/opt",
    )  # exported though the file stays
    assert (cfg / "store").read_text(encoding="utf-8") == "/by/hand\n"
    assert not (cfg / "store.hook").exists()


def test_session_env_option_set_with_no_file_writes_file_and_record(tmp_path):
    cfg = _cfg(tmp_path)
    assert _sync(tmp_path, store="/opt")[0] == ("MEM_STORE", "/opt")
    assert (cfg / "store").read_text(encoding="utf-8") == "/opt\n"
    assert (cfg / "store.hook").read_text(encoding="utf-8") == "/opt\n"


def test_session_env_option_set_creates_the_config_folder(tmp_path):
    _sync(tmp_path, store="/a path/store")
    assert (tmp_path / "cfg" / "agent-memory" / "store").read_text(
        encoding="utf-8"
    ) == "/a path/store\n"


def test_session_env_updates_a_file_it_wrote_when_the_option_changes(tmp_path):
    cfg = _cfg(tmp_path)
    _sync(tmp_path, store="/one")
    _sync(tmp_path, store="/two")
    assert (cfg / "store").read_text(encoding="utf-8") == "/two\n"
    assert (cfg / "store.hook").read_text(encoding="utf-8") == "/two\n"


def test_session_env_memories_file_follows_the_same_rules(tmp_path):
    cfg = _cfg(tmp_path)
    assert _sync(tmp_path, memories="/m")[1] == ("MEM_MEMORIES", "/m")
    assert (cfg / "memories").read_text(encoding="utf-8") == "/m\n"
    assert (cfg / "memories.hook").read_text(encoding="utf-8") == "/m\n"
    _sync(tmp_path)
    assert not (cfg / "memories").exists()
    assert not (cfg / "memories.hook").exists()
    (cfg / "memories").write_text("/by/hand\n", encoding="utf-8")
    _sync(tmp_path, memories="/m")
    assert (cfg / "memories").read_text(encoding="utf-8") == "/by/hand\n"
    _sync(tmp_path)
    assert (cfg / "memories").read_text(encoding="utf-8") == "/by/hand\n"


def test_session_env_does_not_overwrite_an_empty_file_it_has_no_record_of(tmp_path):
    cfg = _cfg(tmp_path)
    (cfg / "store").write_text("", encoding="utf-8")
    _sync(tmp_path, store="/opt")
    assert (cfg / "store").stat().st_size == 0
    assert not (cfg / "store.hook").exists()


def test_session_env_without_a_config_folder_does_nothing():
    # no HOME, no XDG_CONFIG_HOME: no file, no failure; the option is still exported
    assert hook_record.sync_option_file({}, "store", "/opt", "MEM_STORE") == ("MEM_STORE", "/opt")
    assert hook_record.sync_option_file({}, "store", "", "MEM_STORE") is None


def test_session_env_keeps_a_hand_written_file_larger_than_the_limit(tmp_path):
    cfg = _cfg(tmp_path)
    big = b"/" + b"x" * 2_000_000
    (cfg / "store").write_bytes(big)
    assert _sync(tmp_path, store="/opt")[0] == ("MEM_STORE", "/opt")
    assert (cfg / "store").read_bytes() == big
    assert not (cfg / "store.hook").exists()
    _sync(tmp_path)
    assert (cfg / "store").read_bytes() == big


@pytest.mark.skipif(
    sys.platform == "win32" or (hasattr(os, "geteuid") and os.geteuid() == 0),
    reason="file modes do not deny reads on Windows or to root",
)
def test_session_env_keeps_a_hand_written_file_it_cannot_read(tmp_path):
    cfg = _cfg(tmp_path)
    (cfg / "store").write_text("/by/hand\n", encoding="utf-8")
    (cfg / "store").chmod(0)
    try:
        assert _sync(tmp_path, store="/opt")[0] == ("MEM_STORE", "/opt")
        _sync(tmp_path)
    finally:
        (cfg / "store").chmod(0o600)
    assert (cfg / "store").read_text(encoding="utf-8") == "/by/hand\n"
    assert not (cfg / "store.hook").exists()


def test_session_env_survives_a_config_folder_it_cannot_create(tmp_path):
    blocker = tmp_path / "cfg"
    blocker.write_text("a file where the folder goes", encoding="utf-8")
    assert _sync(tmp_path, store="/opt")[0] == ("MEM_STORE", "/opt")  # the hook stays silent
    assert blocker.read_text(encoding="utf-8") == "a file where the folder goes"
