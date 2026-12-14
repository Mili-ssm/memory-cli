"""The child that stands in for `exec` (Task 12d2b3, fix round 1): signals reach it and its death is passed on.

A call that reads standard input and then defers runs `mem-py` as a child. A stub launcher beside a copy of the
binary shows what the caller sees: the same signal death as `exec` gave, and no child left writing after `mem` ended.
"""

from __future__ import annotations

import os
import shutil
import signal
import subprocess
import sys
import time

import pytest
from parity.write_cli_world import (
    Machine,
    environment,
    init_project,
    pinned_env,
    reset,
    write_launcher,
)

if (
    os.name == "nt"
):  # before collection: parametrize lists below name POSIX-only signals (SIGKILL, SIGHUP)
    pytest.skip("POSIX signals and a shell stub launcher", allow_module_level=True)

pytestmark = pytest.mark.slow

QUEUES = "---\ntitle: Queues\ntopics: [queue]\ncreated: '2026-12-01'\nupdated: '2026-12-02'\n---\n\n## Summary\n\nx\n"
# A byte that is not UTF-8 in the text (Python decodes it in a way of its own): the binary reads standard input,
# hands the call over and forwards the bytes to the child.
CALL = ["synthesis", "add", "s:queues", "--section", "Hot", "--body-file", "-"]
FORWARDED_TEXT = b"A \xff byte that is not UTF-8.\n\nSources: experience 2026-12-01\n"
LATE = 3  # seconds the stub waits before it writes; a child that survives the parent writes its file by then


@pytest.fixture(scope="module")
def machine(tmp_path_factory) -> Machine:
    machine = Machine(tmp_path_factory.mktemp("relay-cli"))
    machine.env = pinned_env(machine)
    init_project(machine)
    (machine.store / "syntheses").mkdir(parents=True)
    (machine.store / "mem-store.yaml").write_text("{}\n", encoding="utf-8", newline="\n")
    (machine.store / "topics.yaml").write_text("queue: {}\n", encoding="utf-8", newline="\n")
    (machine.store / "syntheses" / "queues.md").write_text(QUEUES, encoding="utf-8", newline="\n")
    return machine


class Run:
    """`mem` with a stub `mem-py` that first says it started, then runs `script`."""

    def __init__(self, mem_binary, machine, tmp_path, script: str):
        folder = tmp_path / "bin"
        folder.mkdir()
        shutil.copy2(mem_binary, folder / "mem")
        write_launcher(
            folder / "mem-py",
            f'#!/bin/sh\ncat > /dev/null\ngrep SigIgn /proc/$$/status > "$STUB/ignored" 2>/dev/null\n'
            f': > "$STUB/started"\n{script}\n',
        )
        self.out = tmp_path / "out"
        self.out.mkdir()
        work = reset(machine, tmp_path / "work")
        env = environment(machine, work, {"STUB": str(self.out)})
        self.process = subprocess.Popen(
            [str(folder / "mem"), *CALL],
            stdin=subprocess.PIPE,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            env=env,
            cwd=work / "home" / "proj",
        )
        assert self.process.stdin is not None
        self.process.stdin.write(FORWARDED_TEXT)
        self.process.stdin.close()
        self.wait_for("started")

    def wait_for(self, name: str) -> None:
        deadline = time.monotonic() + 30
        while not (self.out / name).exists():
            assert time.monotonic() < deadline, f"the stub never wrote {name}"
            time.sleep(0.02)

    def finish(self) -> int:
        return self.process.wait(timeout=30)


WRITES_LATE = f'sleep {LATE}; : > "$STUB/written"'


# Names, because `signal.SIGHUP` does not exist on Windows and a parametrize list is evaluated at import.
@pytest.mark.parametrize("name", ["SIGTERM", "SIGHUP"])
def test_a_terminating_signal_to_mem_ends_the_child_before_it_writes(
    name, mem_binary, machine, tmp_path
):
    sent = getattr(signal, name)
    run = Run(mem_binary, machine, tmp_path, WRITES_LATE)
    run.process.send_signal(sent)
    assert (
        run.finish() == -sent
    )  # the caller sees the signal, as it would have for the process `exec` replaced
    time.sleep(LATE + 1)
    assert not (run.out / "written").exists()


@pytest.mark.skipif(sys.platform != "linux", reason="the parent-death signal is Linux only")
def test_killing_mem_outright_still_ends_the_child(mem_binary, machine, tmp_path):
    run = Run(mem_binary, machine, tmp_path, WRITES_LATE)
    run.process.kill()
    assert run.finish() == -signal.SIGKILL
    time.sleep(LATE + 1)
    assert not (run.out / "written").exists()


def test_an_interrupt_to_mem_alone_is_survived_and_not_inherited(mem_binary, machine, tmp_path):
    """The terminal sends Ctrl+C to the whole group, so the child gets its own; the parent must outlive it.

    (The stub's shell ignores SIGQUIT by itself, so only SIGINT shows whether an ignore was inherited.)"""
    run = Run(mem_binary, machine, tmp_path, 'sleep 1; : > "$STUB/written"; exit 4')
    run.process.send_signal(signal.SIGINT)
    run.process.send_signal(signal.SIGQUIT)
    assert run.finish() == 4
    assert (run.out / "written").exists()
    if (
        (run.out / "ignored").stat().st_size
    ):  # /proc is there: the child must not have inherited an ignore
        ignored = int((run.out / "ignored").read_text().split()[1], 16)
        assert not ignored & (1 << (signal.SIGINT - 1))


@pytest.mark.parametrize("dying", [signal.SIGINT, signal.SIGTERM, signal.SIGKILL])
def test_a_child_that_dies_by_a_signal_makes_mem_die_by_it(dying, mem_binary, machine, tmp_path):
    run = Run(mem_binary, machine, tmp_path, f"kill -{int(dying)} $$")
    assert run.finish() == -dying


def test_an_exit_code_passes_through(mem_binary, machine, tmp_path):
    assert Run(mem_binary, machine, tmp_path, "exit 9").finish() == 9
