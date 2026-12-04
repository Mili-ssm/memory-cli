"""The command lines `bin/` launchers start through `python -m memory_cli --bin NAME`: one module per launcher.

`auto`: `bin/mem-auto`, one bounded curation run in the background
`capture`: `bin/mem-capture`, the offline trial and the automatic capture of a session
`corroborate`: `bin/mem-corroborate`, the background pass that matches lessons by meaning
`integrate`: `bin/mem-integrate`, joins loose knowledge notes to the parts of syntheses
`integrate_self_check`: the no-model check of `mem-integrate --self-check`, with its fixture store and fake `claude`
`research`: `bin/mem-research`, answers a question from memory and the web
`settle`: `bin/mem-settle`, one bounded settling run in the background
`split_auto`: the unattended split of one synthesis part, called under the caller's run lock (not a launcher)
`synthesize`: `bin/mem-synthesize`, writes syntheses for topics that have none
"""
