# Questions about code: `code_nav`

The agent's `code_nav` tool asks where a symbol is defined, who refers to it, what it is (`hover`), and what is wrong
in a file or in the project (`problems`). It only reads. It is one of the tools that are listed and loaded when needed,
so it costs a request nothing but its name.

- **In the window**, the answer is of the language server that runs there for the file (see the window's list of
  language servers). None is started for a question. A file you have open with changes that are not saved is asked
  about as you see it, and the answer says so.
- **In a terminal's chat, a `-p` run and wherever no server answers**, it is the code index's, by name only: another
  symbol of the same name may be among the lines. The answer says which of the two it is from and why. The index knows
  no problems: then the tool says to run the project's own check.

A question waits 5 seconds at most: a server that hangs, ended or is still starting leaves it to the index. While a
server is still indexing the project, its answer says that more may be found later.

A symbol is given by its name, with a line near it and its file; without them it is asked about where it is declared.
A long answer is cut to a share of the model's window, with the count of what was left out. A path outside the folders
the tools may use is refused as `read_file` refuses it, a place outside them is named without its code, and a file that
may hold secrets is left to `read_file`, which asks you.
