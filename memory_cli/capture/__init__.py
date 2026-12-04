"""Transcript capture: reducing a session transcript to candidate memories and the state of the background run.

`extract`: transcript to compact extract, candidate validation
`codex_rollout`: a Codex rollout to the same extract lines
`event_lines`: the line pieces both decoders share
`state`: state of the background capture run
`prompt`: the brief, the recorded claims and rules a window is given, and its headless command line
`window`: one capture window, from extract to kept candidates
`apply`: kept candidates applied to the project's memory through `mem`
`auto`: what a hook starts, the windows of one session and its status and log
`sweep`: idle transcripts and Codex rollouts that no hook captured
"""
