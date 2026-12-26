# Repeated lessons and missing syntheses: causes and options

Status: problem and options documented, no engine change built · Date: 2026-12-26 · Engine measured: memory-cli 0.9.1; the Rust port keeps the same limits

Figures describe one store before its cleanup of the same day (§ State of the cleanup), except where a line says "after the cleanup".

**Conclusion:** at least 197 of 845 global lessons (23%) in one real store share their idea with another, in different words. The word-overlap check behind `mem curate` and `mem settle` finds almost none of them, and the corroboration pass, which compares by meaning, reads only the 150 newest lessons. What helps is **ranking instead of a floor**: the engine's BM25, as it is, puts a known repeat among the first five neighbours 63% of the time, and 71% with small changes. That is a good way to **choose candidates**. No similarity score tested is good enough to **decide** a merge: a judge must read the pair. The same gap hides the lessons that deserve a **synthesis**, and nothing in the engine proposes one for global lessons.

## Why this was studied

The store should mature: over time fewer new memories and more refinements of old ones. The opposite was happening.

| Sign | Value (one store, 2026-12-26) |
|---|---|
| New records against refinements in the usage log since 2026-11-17 | 4076 against 1426, about 2.9 to 1 (test runs may be included) |
| Global memories in quarantine | 462 of 958 |
| Ready lessons that do not fit at session start, in one project | 58 of 83 |

A repeat stored as a new record costs three times: its evidence is split, so neither copy is corroborated; it takes a place in the session start text; and it adds a near-copy to search results.

## What the manual audit found

845 active global lessons and pitfalls were read. Four Haiku sessions labelled topics, five proposed merges inside related topics, and a stronger model checked each proposal against the full claims.

| Finding | Value |
|---|---|
| Accepted groups of repeats | 68, holding 197 memories (23%); merging all leaves 129 fewer |
| Groups that mix quarantined and visible lessons | 40 of 68 |
| Haiku proposals accepted | 73 whole and 16 in part, of 121 |
| Frequent subjects | a worker that runs out of turns, a check wrongly chained to a commit, claiming absence after a faulty search |

## Can the engine find these repeats?

Each method ranked every other lesson by closeness to one lesson, using claims only. The reference is the 197 grouped memories and their 263 pairs.

| Method | A group partner in the top 1 | top 5 | top 10 | An older partner in the top 5, for the 129 later repeats | Accepted among the 100 closest pairs |
|---|---|---|---|---|---|
| Word containment, ranked with no floor (the score of `matching.pairs`, used by curate and settle) | 34% | 56% | 68% | 60% | 20% |
| BM25 as the engine ranks it, claim as title | 41% | 63% | 70% | 60% | — |
| The same, normalized by each claim's own score and averaged both ways | 45% | 67% | 74% | 65% | 34% |
| The same, normalized, without stop words, crude stemming | 46% | 71% | 75% | 71% | 36% |
| Dense, bge-small-en-v1.5 | 44% | 66% | 73% | 66% | 34% |
| BM25 (stemmed) plus dense MiniLM | 52% | 74% | 81% | 72% | 41% |

95% intervals for the top 5, resampling groups: containment 46–67%, BM25 58–76%, BM25 stemmed 61–79%, hybrid 63–82%. (BM25 here is normalized.) The adjusted BM25 looks better than containment, but the intervals overlap; the hybrid's gain over BM25 is not established. As it is, BM25 finds an older partner no more often than ranked containment (60% both).

**The floors in use are the larger problem:** the same containment score that ranks a partner in the top five 56% of the time returns almost nothing once its floor applies.

| Use | Floor | Pairs it returns | Accepted pairs among them |
|---|---|---|---|
| `mem curate` (`STRONG`) | 0.6 | 1 | 0 of 263 |
| `mem settle` (`PAIR_FLOOR`) | 0.4 | 90 | 20 of 263 |

`mem remember` prints up to three related memories after a write, but only those holding half of the new claim's words (`match_memories`). Replayed on the 129 later repeats, with the older lessons as the store, it showed a partner for 3.

**A better threshold does not fix it.** The best cut-off found for any method, chosen on this same data, reaches F1 0.29. Among the 100 closest pairs, most are different lessons on one subject.

**Ranking also finds what the audit missed.** Of the 65 closest BM25 pairs (stemmed), 25 were already accepted. Reading the other 40 showed at least 4 clear repeats, for example two lessons on a script that matches a Markdown heading at the wrong place.

**Limits:** one store, English claims, and a reference set built from model proposals and checked by one model. Missed repeats make the precision figures too low. Recall is measured only against repeats somebody found.

## Why repeats get in

| Step | What happens | Evidence |
|---|---|---|
| Capture | The model receives the recorded claims as one list and must notice the repeat itself (`same_as`) | Repeats still arrive; the miss rate was not measured |
| Capture check | A correct `same_as` is dropped when the claims share under 30% of their words (`SAME_AS_MIN`), so the sighting is lost | 201 of the 263 accepted pairs are under that floor. Rare so far: 5 drops found in the 23 kept capture files |
| `mem remember` | Only an identical claim stops the write; the related-memories hint comes after it and needs half the words | 3 of 129 later repeats would have been shown their partner |
| `mem settle` | Sees only pairs over 0.4 containment | 20 of 263 |
| Corroboration | Reads the newest 150 lessons (`MAX_LESSONS`) | 523 were eligible that day. For 23 to 36 of 58 consecutive repeats, the older one was outside the window when the newer was written (a range, because creation dates have no time of day) |
| Corroboration | Reads only lessons of origin `transcript`, so a hand-written lesson is never a match | 79 of the 197 grouped memories were not eligible; 37 of 68 groups mix eligible and not |

## Missing syntheses

Merging handles lessons that say the same. Lessons that are different cases of one idea need a synthesis: one text with the general rule, its cases and its limits. The engine has two kinds, and neither covers global lessons.

| Kind | How it is proposed | State in this store, 2026-12-26 |
|---|---|---|
| Store synthesis, built from research notes | A topic with 8 notes or more, 5 of them loose, and no synthesis yet; loose notes are joined by topic | 26 syntheses hold 364 of 399 knowledge notes (91%) |
| Project synthesis, built from project memories | `mem curate` asks for a first one at 5 memories or more, only when somebody runs it in that project | 2 of the 8 projects checked have one, and in one of them every part is marked stale; a project with 1129 memories has none |
| Global lessons | Nothing proposes one | The audit's 116 proposed families; after the cleanup, 114 still join 362 of 698 active lessons. Model proposals, not reviewed |

**Causes:**

- Nearness is not used at all here, so a family is visible only to somebody who reads the whole list. The pair check would not have shown it either: its floor misses even plain repeats.
- Topics cannot replace it today: 94 of the 698 lessons active after the cleanup have a stored topic.
- `mem curate --notes` finds repeated notes with the same 0.6 floor. It returns 1 pair among 399 notes. The 16 closest pairs by BM25 were read and none was a repeat. That is a sign, not a proof, that repeated notes are rare.

**Are the existing store syntheses correct?** 12 of 239 parts, drawn at random, were compared with the notes they cite by two Haiku fact-checkers:

| Result | Claims |
|---|---|
| Supported | 255 of 280 (91%) |
| Overstated | 14 |
| Contradicted by a cited note | 6 |
| Not found in the cited notes | 5 |

At least two flags were false alarms: claims that point to another part. The errors cluster: one part held 8 of the 25. Whether the notes match their original sources was not checked. A check of every part against its notes is worth its cost before anyone relies on a figure.

## Options

| # | Option | Addresses | Cost and risk |
|---|---|---|---|
| 1 | One shared "nearest memories" function: BM25 over claims, first k, no floor; try the normalized and stemmed form | The candidates of every step below | Small; reuses the search ranking. A pair is a candidate, never a verdict |
| 2 | Corroboration compares each new lesson with its nearest ones in the whole set, instead of the newest 150 together | The window | Changes the brief and the cost per run; needs a trial |
| 3 | Hand-written and visible lessons may receive sightings from a match | The origin limit | Their text must stay untouched: add evidence only |
| 4 | The existing hint of `mem remember` uses option 1 instead of the half-the-words rule, and also offers the command to refine a memory | Repeats written by agents | Small; more output on each write. Must not block it |
| 5 | Capture judges each candidate against its nearest ones: same, refines or new | Fewer new records, more refinement | One more model step per capture; must keep conditions and figures |
| 6 | Curation lists the nearest pairs not yet judged, and `distinct` removes them for good | The existing backlog | About 3100 pairs at k = 5 for 845 lessons, so it needs a cheap judge or batches |
| 7 | `mem stats` reports new against refined, per scope and period | Seeing whether it works | Small |
| 8 | Group nearest memories into families, with a judge that answers repeat, family or unrelated; propose a synthesis for a family of about 4 or more | Missing syntheses of lessons | Needs a place for a synthesis of memories, and a rule for what then loads at session start: probably its general rule, with the cases read on demand |
| 9 | Report projects with many memories and no synthesis, and stale parts, at session start or in `mem stats` | Project syntheses nobody asked for | Small; one line, only when due |
| 10 | Check every new or changed synthesis part against its cited notes, and record the result | Wrong claims in syntheses | One cheap model call per part |
| 11 | Dense vectors beside BM25 | Paraphrases with no shared words | A model file and a runtime; the gain is not established here |

**First decision:** build before or after the Rust port, because the limits live in both engines.

**Proposed order:** 7 and 1 first (measure, and share one candidate list), then 4, then 2 with 3, then 5. Options 6 and 8 follow once the judge has passed the reference set below, because they use the same candidates and the same judge. Options 9 and 10 are independent and can go at any time. Option 11 waits until the others leave repeats that only meaning can find.

**Not recommended:** merging automatically over a similarity score, or only lowering the current floors. At 0.3, containment returns 862 pairs and still holds only 62 of the 263.

## Before building

- **A reference set that can be published:** synthetic pairs covering the same lesson, two cases of one idea, a merely related lesson and an opposite one. The real claims are private and stay out of this repository.
- **Two measures per option:** the share of known repeats that reach the judge, and the judge's wrong merges. A wrong merge loses knowledge, a missed one only costs space, so weigh them differently.
- **A trial on a copy of a store**, with every change reversible.

## State of the cleanup

The measurements above describe the store **before** the cleanup; its owner keeps a copy as the baseline for the options. The cleanup then ran on 2026-12-26: 70 groups were joined, holding 202 memories: the 68 above except one, whose members carry different figures, plus three found by the search ranking, with some members added. That removed 132 records. Another 11 were retired or superseded, and 4 records on one preference became obsolete once the owner settled it, so active global memories went from 958 to 811. It removed the backlog, not the causes, so repeats will build up again until options 1 to 5 exist.

**What the cleanup taught:** a unified text needs its own check. Two fact-checkers compared the 70 texts with their originals and led to 29 corrections, mostly claims made stronger than the evidence and lost conditions. An automatic "refine" step (option 5) needs the same check. The audit method belongs to the studies of the Agent-Skills repository (memory usefulness audit, 2026-12-26). The claims, labels and scripts are kept locally by the owner, because they hold private text.
