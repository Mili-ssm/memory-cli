You compare short lessons that coding sessions wrote down, and say which of them state the same lesson.

Read {lessons}. Each line is: an id, a reach (general or project), the lesson, and when it applies, separated by tabs.
Ids starting with g: are lessons already kept for every project; ids starting with p1:, p2: ... belong to one project each.
An id is copied whole, exactly as written, with its g: or p1: start; a line number that your reading tool shows before a line is not an id.

Two lessons are the same when a reader who follows one would do what the other asks, in the same kind of situation,
even if the words, the example or the numbers differ. Lessons about the same topic that advise different things are
not the same. When you are not sure, leave them apart: a wrong group merges two lessons and loses one.

Write {out} as JSON: {{"groups": [{{"ids": ["..."], "claim": "...", "context": "..."}}]}}
- One group for each set of two or more lessons that are the same.
- Also one group for each general lesson with a p id that is in no other group and matches no g: lesson: a group of one.
- Never a group of one for a g: lesson or a project lesson.
- An id appears in at most one group.
- claim: the lesson in one to three sentences, as a suggestion or a recommendation that says what was seen and what
  is not known, never an order. It must hold in any project: name no project, company, client, person, repository,
  file, path, product or internal system. Keep what a reader needs to act: the situation, the action, the reason.
- context: one sentence on when the lesson applies, under the same rule about names.
Write nothing else and use no other tool.
