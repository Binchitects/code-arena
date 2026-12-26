# Mentions and pictures in a message

An `@` at the start of a message, or after a space or a bracket, names something that goes with it. It works in the
terminal chat, in the window and the page, and in a `-p` prompt. The message keeps the words as you typed them.

| You type | The model is sent |
|---|---|
| `@src/a.rs` | the file's lines, as many as its share of the window holds, then where to read on |
| `@src/a.rs:12-30`, `@src/a.rs:12` | those lines, with three around them |
| `@src/` | the list of the folder |
| `@"my notes.md"` | the same for a name with spaces |
| `@shot.png` | the picture itself, when the file is a PNG, JPEG, GIF or WebP by its first bytes (not by its name) |
| `@sym:park`, `@sym:Car.go` | the lines of that function or type, with its path, from the code index `code_symbol` uses; when several have the name, where each is |
| `@https://docs.example/page` | the page as [`web_fetch`](web-fetch.md) reads it |

What cannot be sent stays as typed, and for a picture, a symbol or an address you are told why. A file or a folder of that
very name comes first.

- **Files** are read in the folders the tools may use. Naming a file is your word to send it: a deny rule for `read_file`
  does not hold back a text file you name.
- **Pictures and symbols** are held to what `read_file` may read unasked: those folders, no file a deny rule of
  `read_file` names, and none that may hold secrets unless a rule or the mode allows it.
- **An address** is read only where `web_fetch` would run without asking: a rule such as `web_fetch(domain:docs.example)`
  under `permissions.allow`, or `yolo` mode. Otherwise the note names the rule. Addresses on this machine and its network
  are refused, `tools.webFetch: off` turns it off, and hooks for `web_fetch` run. A message reads three pages at most, in
  20 seconds. A goal's next turns do not send a page or a picture again that the model still has. An address with a bracket or a comma in it is typed in quotes: `@"https://x.example/a_(b)"`.

In the window, `@sym:` opens a list of the project's functions and types.

## Pictures without Arena

With a provider of your own or a local model, pictures can be attached without signing in to Arena: "Attach Pictures…", a
drop or a paste in the window, `/image` in the terminal, or a mention anywhere. Other files need Arena, which reads them.

- `/image PATH` adds a picture to your next message, `/image` says what waits, `/image clear` lets it go.
- A picture may hold 5 MB. A message carries ten pictures at most, of 20 MB together. A larger one is refused with its
  size; it is not made smaller for you. You are told which pictures of a message were too many.
- A model is sent pictures whatever its provider's list, or Arena's, says of it: the list may be wrong, or know nothing
  of a model. When the list says that the model does not see, you are told so once, and the pictures are sent to find out.
- When the server says that the model takes no pictures, the question is asked again at once without them, and you are
  told. From then on that model gets the names of your pictures only. Code Arena finds out anew when it is started again,
  when the model list changes, and when you ask for it anew (`/model` in the terminal).
- One picture that is refused for itself (too large, or broken) changes nothing for the next one.
  When it says nothing, the picture is sent. If the provider then refuses it, you are told, and the message is sent
  again once without it.
- A picture counts as about a thousand tokens in the context's estimate. When older messages are summarized, their
  pictures go; the summary keeps their names.
- "Answer again" sends the question with the pictures it had. A question sent again in new words after a restart names
  the attached ones and does not show them: attach them again.
