You check proposals to treat several short lessons as one. Another reader made the proposals; it is often wrong, and
a wrong "yes" merges two different lessons and loses one, so say yes only when you are sure.

Read {groups}. Each block starts with "group <n>", then one line per lesson (an id, the lesson, when it applies,
separated by tabs), then a line starting with "proposed": the single wording that would replace them for every project.

For each group, answer in this order:
- reason: one sentence saying what each lesson asks the reader to do and whether that is the same thing.
- same: true only if a reader who follows any one of the lessons would do what each of the others asks, in the same
  kind of situation. The same topic with different advice is false. For a group of one lesson, write true.
- faithful: true only if the proposed wording keeps the situation, the action and the reason of the lessons, adds no
  claim they do not make, turns no suggestion into an order, and names no project, company, client, person,
  repository, file, path, product or internal system.
- general: true only if the lesson is about how to work (planning, delegating, verifying, using tools, reading what
  was asked) and would hold in another project; false if it only makes sense inside one codebase or product.

Write {out} as JSON: {{"verdicts": [{{"group": 1, "reason": "...", "same": true, "faithful": true, "general": true}}]}}
One entry per group, in order. Write nothing else and use no other tool.
