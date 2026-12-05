"""Session start and compaction: the handoff block of a compaction summary and the notices printed at session start.

`handoff`: parse the handoff block of a compaction summary
`compact_log`: the check behind `mem compact-log` and `mem hook post-compact`: the lines to print and the log line
`cwd`: the project folder a hook payload names (`cwd_of`)
`index_rules`: the fixed rules text of the session start (also the hook's fallback)
`notices`: store lines of the session index: held-back and due notes
"""
