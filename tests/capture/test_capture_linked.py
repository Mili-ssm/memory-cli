"""The capture run skips a project whose link cannot be reached, and never creates a local `.memory/`."""

import shutil

from capture_world import auto, log_lines
from memory_cli.memories import locations


def test_an_unreachable_link_skips_the_run_and_creates_no_local_folder(
    world, monkeypatch, tmp_path
):
    shutil.rmtree(
        world.project / ".memory"
    )  # the world's own memory: this project is linked instead
    store = tmp_path / "store"
    (store / "projects").mkdir(parents=True)
    (store / "mem-store.yaml").write_text("format: 1\n", encoding="utf-8")
    monkeypatch.setenv("MEM_STORE", str(store))
    locations.forget_resolution()
    locations._set_registry_link({"MEM_DATA": str(world.data)}, world.project, "linked")
    done = auto(world)
    assert done.returncode == 0 and world.calls() == []
    assert log_lines(world)[-1]["skipped"] == "the project's linked memory folder cannot be reached"
    assert not (world.project / ".memory").exists()
