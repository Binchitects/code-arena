---
name: codemod
title: Change a pattern everywhere
description: Make the same edit across many files, tried on two first. Use for API migrations and mass renames.
parameters:
  - { name: change, description: "What to change, from what to what" }
  - { name: where, description: "The folders or files", required: false, default: "the whole project" }
---
Make this change in {{where}}: {{change}} ($ARGUMENTS).

1. **Say the pattern**: write down one real place before and after, and what looks alike but must stay. Count the matches with grep first.
2. **Choose the tool**: if `ast-grep` is installed (`ast-grep --version`), write a rule for it, since it reads the code and not the text (`ast-grep run --pattern '…' --rewrite '…' --lang …`, which only shows the change until `--update-all`). Else write a script for `run_code` that uses the file tools. Install nothing.
3. **Try it on two files** that differ from each other. Show their diff, and read it for what the pattern caught by mistake: strings, comments, a name of another thing. Correct the rule until both are right.
4. **Run the rest**, leaving out generated files, vendored code and what git ignores. Format only the files changed.
5. **Look for what is left**: search for the old form again. What still matches is either meant to stay or to be done by hand.
6. **Run the tests** and the build, and fix what the change broke.

End with four lists: the files changed (how many, and their names where they are few), the files skipped and why, the matches left with path:line, and what the tests said.
