[← README](../../README.md) · [Docs index](../README.md) · [Search](README.md)

# Ask: questions answered from your files

Ask is part of [Find](find-file.md). Type a question in your own words, such as *how does
our Entra sign-in flow work?* or *what did we decide about the fuel budget?*, and press
**Ctrl+Enter** (desktop app) or **Alt+Enter** (terminal app), or **Enter** on the *Ask* row at
the top of the list.
Coxswain finds the passages of your files closest in meaning to the question, from
anywhere in a document: the whole text has vectors, not only its start
([what is covered](meaning.md#how-it-works)). It gives the chat model as much as the model can
take: each passage with the ones before and after it, so it reads as a whole, and more from the
files that match best. A question about the folder as a whole (*what is this repository's code
about?*) gets its README, project files and folder tree too ([How much it reads](#how-much-it-reads)).
The chat model on your own server, or the one [built into Coxswain](ask-builtin.md), then writes
a short answer from only those sources, and cites them as **[1]**, **[2]**. The sources are
listed under the answer, numbered the same way, under a line that says how much was read, and
**Enter** on one takes you to the file.

The answer opens in place of the list; **Esc** goes back to the list. Nothing is kept: the
questions and answers exist only while Find is open, and closing it forgets them.

<picture><source media="(prefers-reduced-motion: reduce)" srcset="../screenshots/ask.png"><img src="../screenshots/ask.gif" alt="Ctrl+F opens Find, rocket fuel cost is typed and Ctrl+Enter asks; the sources show at once under the line Waiting for qwen3:8b to answer, then the answer appears in place, The rocket fuel costs 2,105 kEUR in April and 2,655 kEUR in June [1], and the same figures in Danish [2], with the dim line 3 excerpts from 3 files, about 110 words over the numbered sources budget.txt, budget-da.txt and rocket-equation.md and the line Ctrl+C Copy · Enter ask, or go to the source"></picture>

*`qwen3:8b` on Ollama on the same machine, the model already loaded.*

## Contents

- [What it needs](#what-it-needs)
- [How to use it](#how-to-use-it)
- [How much it reads](#how-much-it-reads)
- [What you see](#what-you-see)
- [Formulas and formatting](#formulas-and-formatting)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [A chat-only server](#a-chat-only-server)
- [Thinking](#thinking)
- [Questions](#questions)

## What it needs

1. [Search by meaning](meaning.md) turned on, with the built-in model or [a server](servers.md).
   Ask looks for the passages the same way Find picks the files *About this*.
2. A **chat model**: the [built-in one](ask-builtin.md) (Qwen3, downloaded once, no server; on a
   Mac it runs on the GPU), or one on a server you run:
   - With the vectors from Ollama or an OpenAI-style server (Lemonade, LM Studio, llama.cpp,
     vLLM), the chat model is on **that same server**, with the same address and API key, unless
     you set a *Chat server*.
   - With the built-in model, the chat model is on **Ollama on this machine**
     (`http://localhost:11434`).
   - With a server that only chats and makes no vectors (Basalt, for example), set it as the
     *Chat server* ([A chat-only server](#a-chat-only-server)): search by meaning keeps its own
     vector source.

   For example `qwen3:8b`, `llama3.1:8b` or `gemma3:12b` on Ollama (`ollama pull qwen3:8b`), or
   the name Lemonade or LM Studio lists. A model that reasons aloud (`<think> … </think>`) is
   fine: only its answer is shown. Ask asks it not to think first, so the answer starts at once
   (see [Thinking](#thinking)).

Ask never uses a service on the internet unless you point the server address at one yourself.

## How to use it

The guided setup does all of it, with a test question: [Smart search in a few minutes](setup.md)
(**Set up…** in *Settings → Finding files* or *Overview*, or the level *Names, text, meaning
and Ask* there; or `coxswain --setup-search`). By hand:

1. **Set the chat model** once. Desktop app: **Ctrl+,** → *Finding files* → *Details* →
   *Ask* → *Chat model*: one list with the server's models under *On Ollama at localhost:11434 ·
   on the graphics card (…)* and the built-in ones under *Built in · on the CPU*, then *Another
   model…* and *Off*. Only models that can answer are listed: on Ollama, models that only make
   vectors, such as `bge-m3`, are left out. A pick sets it at once. Terminal app: **Enter** on
   *Chat model* in *Settings → Finding files → Ask* opens the same list, or
   `coxswain --meaning ask qwen3:8b`. On Ollama a missing model is pulled first. A model that
   cannot answer is refused with the reason (below), in both apps.
2. Open Find (**Ctrl+F**) and type the question. The first row reads **? Ask: "your
   question"** once there are two words or more, or a `?` at the end (a question ending in `?`
   puts the cursor on it). Press **Enter** on it, or **Ctrl+Enter** (desktop) / **Alt+Enter**
   (terminal) from any row. **Ctrl+F7** (the F9 command list calls it *Ask your files*) opens
   Find straight at the *Ask* kind, where **Enter** asks; inside Find it asks what is typed. A
   `?` typed first does the same: `? what does it cost`.
3. The list gives way to the answer, and the *Ask* kind is lit. The sources come first, then the
   answer, word by word. Until the first word comes, the answer says *Waiting for qwen3:8b to
   answer: a model that is not loaded yet takes a while…*, with whatever server it is on.
4. Ask a **follow-up** the same way: *and in Danish?*, *who wrote that?*. The questions and
   answers before it go along, and the passages are looked up with the question before it too,
   so short follow-ups work.
5. **Up** / **Down** move through the sources of the last answer. **Enter** with the field empty
   goes to that file: the active panel opens its folder with the cursor on it. In the desktop
   app a click on a source or on a **[n]** in the answer does the same. **F4** edits the source,
   and **F3** views it in the terminal app. **Down** past the last source goes on to the links in
   the answer, framed or highlighted there, and **Enter** on one asks before it opens
   ([Formulas and formatting](#formulas-and-formatting)).
6. **Esc** goes back to the list (the conversation stays until Find closes); **Esc** there closes
   Find and forgets the questions. An answer still being written stops when Find closes,
   also while the server is still loading the model and has not said a word.

**Only one folder:** switch Find's scope to the active panel's folder with **Ctrl+F** inside Find
(*In rocket*): Ask then takes its passages from the files in that folder and below.

| Key | Desktop app | Terminal app |
|---|---|---|
| **Ctrl+Enter** / **Alt+Enter** | **Ctrl+Enter**: ask what is typed, from any row | **Alt+Enter** (**Ctrl+Enter** where the terminal reports it) |
| **Ctrl+F7** | Open Find at *Ask*; inside Find, ask what is typed | The same |
| **Enter** on the *Ask* row, or with a question typed in the answer | Ask it | The same |
| **Enter** with the field empty, in the answer | Go to the source under the cursor; on a link, ask whether to open it | The same |
| **Up** / **Down** | Move through the last answer's sources, then its links | The same |
| **Ctrl+F** / **Alt+F7** | Switch the scope: everywhere or the panel's folder | The same |
| **Ctrl+C**, in the answer | Copy the last answer as the model wrote it; with text marked, that text | Copy the last answer as the model wrote it |
| **F3** | Nothing: the preview pane is under Find | View the source |
| **F4** | Edit the source | The same |
| **Esc** | Back to the list; again: close and forget | The same |
| Mouse | Click a source or a **[n]** to go to it, *Copy* under an answer to copy it, a link to be asked whether to open it | None |

## How much it reads

Ask fills the chat model's context, not a fixed number of passages. What fits is the context
less the rules, the questions and answers before, the question and 1,024 tokens kept for the
answer (4,096 when the model thinks first, [Thinking](#thinking)); a token is counted as 3 bytes of text, on the safe side (English is nearer 4).
The answer stops where that room ends, ending in *…*: a model that runs on (a file can tell it
to repeat a word for ever) stops after about 750 words, not minutes later.

| Chat model | Context | Sources, about |
|---|---|---|
| On a server (Ollama, Lemonade, LM Studio, llama.cpp, vLLM) | `ask_context`, 8,192 tokens by default | 20 KB: 2,500–3,000 words |
| Built in, on a Mac's GPU | 8,192 tokens; Qwen3 14B 16,384 | 20 KB; 45 KB with Qwen3 14B |
| Built in, on the processor | 2,048 tokens | 2.5 KB: the closest three or four passages |

The processor keeps the small one because one without candle's quick kernels reads a prompt at 10
to 40 tokens a second: a full context would mean minutes before the first word.

**Excerpts, not loose passages.** The 48 passages closest to the question (four of a file at
most, from 16 files at most) are grouped by file, the file with the closest passage first. Each
hit comes with the passage before it and the one after it in the same file, when they fit; the
first file gives up to four hits, the second three, the third two, the rest one. Neighbouring
passages are joined into one excerpt without the 20 words two passages share where a paragraph
was cut, and a file's excerpts stay in their order, with `[…]` between them. Each file is one
source. Text that is the same in two files (a copy) is given once.

**Near copies, once.** Before the files are chosen, a passage whose vector is near the same as
one already taken from another file (a cosine of 0.97 or more: a copy, the same text with
another date or version number, a report saved again as a PDF) is folded into it. The file with
the closest passage stays; the copies take none of the 16 places, so a different file gets one,
and the source says how many it stands for: *and 3 similar files*. Only the passages already
looked up are compared, with each other, and nothing is read again. Measured with bge-m3 and
all-minilm, a copy with a changed date or number scores 0.99 and up, the same passage with a
sentence added 0.91 to 0.94, and two passages on one subject below 0.75: those stay apart.

**A question about the whole folder.** When the question asks what the folder, the project, the
repository or the code is or is about (*what is this repository's code about?*, *explain this
project*, *give me an overview*, *hvad handler denne mappe om?*, *worum geht es in diesem
Projekt?*), or how it is built (*what is the architecture?*, *which libraries does it use?*,
*which crates?*), Ask first reads an overview of Find's scope or, with the scope on everywhere, of the
active panel's folder, in up to three fifths of the room:

1. the README at its top (`README.md`, `README`, `readme.txt`, …), up to half of that;
2. the tree of its folders, up to a quarter, two levels deep, 40 entries a folder, without hidden folders, the
   folders in *Left out everywhere* (`text_exclude`: `node_modules`, `target`, `build`, `dist`, …)
   and the plain names in its `.gitignore`;
3. for a project (a folder with `.git` or a project file), its map: each project file with what
   it uses, each workflow, each file of code with what it says it is and its public items, in up
   to half of the room, the README and the tree getting less then ([Ask about code](ask-code.md#the-map-of-a-project));
4. its project files up to three levels deep, up to an eighth each: `Cargo.toml`, `package.json`, `pyproject.toml`,
   `go.mod`, `pom.xml`, `build.gradle`, `*.csproj`, `CMakeLists.txt`, `flake.nix` and others;
5. its docs index: `docs/README.md` or `docs/index.md`.

A file that would get less than 200 bytes is left out, so a small context (the built-in model on
a processor) gets the start of the README and the tree rather than scraps of everything.

The closest excerpts fill the rest. Each of these is a source of its own and can be cited; the
tree's source is the folder itself, and **Enter** on it opens it. When nothing in the files is
close to the question but it names the folder or the code (*how is the code laid out?*), the
overview alone answers.

The words are recognised in the app's languages. A question they miss gets the closest excerpts
alone, as before.

**A player in a game database.** A games database is thousands of near-alike move passages, so
the closest of them say little about a player. When a question names a player of a game file
in the folders Find reads (a PGN file, a SCID or ChessBase database over 4 MB, whose games
table is kept: [Finding games](../previews/chess.md#finding-games)), Ask is first given, from
that table, a summary of the player whose name holds most of the question's words: how many
games and of which years, the results as White and as Black, the openings and the opponents met
most, the wins over the highest rated and a few games, each with its number (*game 3898508:
Aronian, Levon – Carlsen, Magnus · 41st Olympiad Open 2014 · …*). It takes up to a quarter of
the room, one source per database; **Enter** on the source (desktop: a click on its number in
the answer) opens the database. *Who is Levon Aronian and
what do we have about him?* is answered from his games in Lumbra's Gigabase, all 12 million of
them looked through, not from the eight passages nearest the question. Nothing is sent
anywhere: it is read on this machine, as the rest.

## What you see

- **Not set up yet**, the *Ask* row says what is missing: *Ask your files a question · needs
  search by meaning first*, or *· choose a chat model*, with *Set up* (desktop app: a link that
  opens the [setup guide](setup.md); terminal app: **Enter** runs `coxswain --setup-search`).
  **Delete** (or **×**) sends the row away for good; **Ctrl+Enter** / **Ctrl+F7** still show what
  Ask needs.
- **A model that cannot answer**: when the chat model only makes vectors, the *Ask* row and the
  answer's place say so (in red in the answer), for example *bge-m3 only reads meaning and cannot answer: choose
  a chat model, e.g. qwen3:8b.*, with the link *set it up* (desktop app), and **Enter** does not
  send the question. A model the server does not have shows the server's message, such as
  *model 'qwen3' not found*. Settings shows the same line in red under *Chat model*.
- **Ready**, before the first question: *qwen3:8b answers from the passages of your files closest
  to the question, citing them as [1], [2]. Nothing is kept.*
- **Each question** is in bold (desktop app) or after `›` in the search colour (terminal app),
  and its answer is under it. While it is being written, a blinking **▍** ends the answer.
- **Formulas, code, lists, tables and bold text** are shown as such, not as the Markdown and LaTeX
  the model writes ([Formulas and formatting](#formulas-and-formatting)).
- **Citations** **[1]**, **[2]** are underlined links in the desktop app; hover one for the
  file's path.
- **How much was read**, over the sources, dim: *12 excerpts from 10 files, about 2600 words*.
  A question about code says so first: *Code question: 9 excerpts from 6 files, about 2000 words*
  ([A question about code](ask-code.md#a-question-about-code)). When only the folder's overview
  answers, because the files could not be searched, the reason follows on the same line.
- **The sources** are a numbered list under each answer: the file's name and its folder, and
  for a source that stands for near copies, dim after it, *and 3 similar files*
  ([Near copies, once](#how-much-it-reads)). The cursor marks the one **Enter** goes to. A
  source on a disk that is not plugged in is marked *on BACKUP1 — not plugged in*; **Enter** on
  it says *Plug in BACKUP1 to open this file* until the disk is back
  ([Removable disks](removable-disks.md#opening-a-file-of-a-disk-that-is-away)).
- **Errors** show in red under the question: the server's own message, such as *model "qwen3:8b"
  not found*, or *Nothing in your files is close to the question.* When the files could not be
  looked at, it says why instead: the search helper does not run, the embedding model does not
  answer, or [its weights are others now](servers.md#the-model-changed-under-its-name-what-now).
  While files are still being read for search by meaning, it says how many of them can be searched
  so far.
- **The footer**: *Enter ask, or go to the source · ↑↓ sources · F4 edit · Esc back to the list*
  (the terminal app adds *F3 view*). Once there is an answer it begins with
  *Ctrl+C Copy*, and with *↑↓ links, after the sources* when the answer has links.

## Formulas and formatting

Chat models write Markdown, with formulas in LaTeX. Both apps show what it means:

| In the answer | Desktop app | Terminal app |
|---|---|---|
| Formulas: `$…$` and `\(…\)` in a line, `$$…$$` and `\[…\]` on a line of their own | Drawn, as in the [Markdown preview](../previews/documents.md) | In Unicode: `x² ≤ √n`, `∑ᵢ₌₁ⁿ i`, `(a+b)/2`, `(1/2)mv²`. One that Unicode cannot write (a matrix, an index with no small letter) is its LaTeX without the `$`, in the colour of code |
| Bold, italics, headings | In that style | Bold, italics; a heading is bold |
| Lists, quotes, tables | As such | The same; a table wider than the window wraps |
| Code | In the font for code, a block in a frame | In the colour of code |
| A link | Underlined. A click, or **Down** to it past the sources and **Enter**, shows the whole address, its host on a line of its own, and asks *Open this address in your browser?*: **Enter** opens it (a held **Enter** that asked opens nothing: wait a moment, and let the key go in the desktop app), **Esc** goes back to the answer | Underlined, its address after it. **Down** and **Enter** as in the desktop app, but **Enter** opens it only once the whole address is on screen and a moment has passed (an earlier press says *Not opened yet: press Enter again in a moment.*): in a window too small for it, the status line says *Enter opens nothing yet: enlarge the window to see the whole address.* The address always goes to the clipboard too, so over ssh, where no browser opens, you can paste it |
| A picture | A link to it, never loaded | The same |

![The desktop app: the question what is the rocket equation, and what do the stage masses add up to?, and the answer with its formulas drawn in the line, Δv = vₑ ln m₀/m₁ with the fraction stacked and the sum over the stages with its limits, the source number [1] underlined, the link Copy under it and the sources rocket-equation.md and architecture.md](../screenshots/ask-formulas.png)

![The terminal app with the same question: the formulas in Unicode, Δv = vₑ ln (m₀/m₁) and m₀ = ∑ᵢ₌₁ⁿ mᵢ, the source numbers [1] in yellow, and the key line Ctrl+C Copy · Enter ask, or go to the source](../screenshots/tui-ask-formulas.png)

- A `$` that is money or a variable stays a `$`: `$5 and $10`, `$HOME`. A **[1]** in code or in a
  formula is part of it, not a source; in a link it is the link's text.
- A formula that defines commands of its own (`\def`, `\newcommand`) shows as its LaTeX: a short
  one could keep the app busy for minutes.
- While the answer is written, a formula on a line of its own stays as text until its end has
  come, and what stands above the last paragraph is not drawn again.
- **Copying** gives the model's own text, Markdown and LaTeX as it wrote them: *Copy* under the
  answer (desktop app), or **Ctrl+C** (your key for *Copy to clipboard*) in both apps for the last
  one. In the desktop app, text you mark is copied as it reads, its formulas as LaTeX.

## Settings and config.toml

| Item (*Settings → Finding files → Details*) | Key | Type, default | Does |
|---|---|---|---|
| *Chat model* | `[search] ask_model` | string, `""` | The model that writes the answers: a server's (`qwen3:8b`) or a built-in one (`builtin:qwen3-1.7b`, `builtin:qwen3-4b`, `builtin:qwen3-14b`, or any GGUF file on Hugging Face as `builtin:owner/repository/file.gguf`, [Ask without a server](ask-builtin.md)). Empty: Ask is not set up |
| *Chat model*, the list | none | | Every model Ask can take, by where it runs, the recommended one and those *slow here* marked; a built-in one is downloaded when picked. Deleting is under [Built-in models](models.md) |
| *Chat server* | `[search] ask_url` | string, `""` | The address of a server that only chats; empty: Ask uses the server that makes the vectors ([A chat-only server](#a-chat-only-server)) |
| *Chat server speaks* | `[search] ask_engine` | `"openai"` / `"ollama"`, `"openai"` | What the chat server speaks; used only when *Chat server* is set |
| *Chat server's API key from the environment variable* | `[search] ask_key_env` | string, `""` | The variable that holds the chat server's key (OpenAI API only); the key itself is never in `config.toml`. On macOS Coxswain reads it once and wipes it from its own environment, so programs started from Coxswain do not get it ([program plugins](../plugins/programs.md#the-sandbox)) |
| *Model for code questions* | `[search] ask_code_model` | string, `""` | The chat model for questions about code, on Ask's server (the *Chat server* when set); empty (*Same as Ask*): Ask's own ([A model for code questions](ask-code.md#a-model-for-code-questions)) |
| *Let the model think first* | `[search] ask_think` | bool, `false` | Off: a model that thinks first (Qwen3, DeepSeek-R1, …) is asked not to. On: it thinks, many seconds before the first word ([Thinking](#thinking)) |
| *Context for a server's model (tokens)* | `[search] ask_context` | number, `8192` (2,048 to 131,072) | The tokens a server's chat model is given, sources, question and answer together. Ollama is asked for this context (`num_ctx`); an OpenAI-style server must be set to at least as much. Not for the built-in models ([How much it reads](#how-much-it-reads)) |
| *Meaning* → *Made by*, *Server*, *API key from the environment variable* | `meaning_engine`, `meaning_url`, `meaning_key_env` | | The server Ask talks to, unless *Chat server* is set |
| (none) | `[keys] ask` | list of keys, `["Ctrl+F7"]` | The keys that open Find at Ask ([Changing keys](../customise/keys.md)) |

```toml
[search]
meaning = true
ask_model = "qwen3:8b"
```

## In the terminal app

Ask is the same: type in Find and **Alt+Enter** (or **Ctrl+F7** for `ask: `, type, **Enter**). The answer wraps in the window and scrolls
so its end stays in sight. Set it up with:

```sh
coxswain --meaning ollama            # or: --meaning on, --meaning server URL MODEL
coxswain --meaning ask qwen3:8b      # pulled on Ollama when missing
coxswain --meaning ask off           # Ask off again
```

## Thinking

Models such as Qwen3 think before they answer. Coxswain never shows the thinking, so the user
would wait for nothing: with `qwen3:8b` on an RTX 4070 laptop GPU the first word came after
15–28 seconds. Ask therefore asks the model not to think:

| Server | How |
|---|---|
| Ollama (0.9 or newer) | `"think": false` with the question; a model that cannot think is not affected, an older Ollama ignores it |
| OpenAI-style (Lemonade, LM Studio, llama.cpp, vLLM) | ` /no_think` at the end of the question, for Qwen3's hybrid models only (not its *coder* or *instruct* models, which do not think) |

With it the first word comes in 0.3–0.4 seconds once the model is loaded.

**The context.** On Ollama, Ask also asks for a context of `ask_context` tokens (`num_ctx`,
8,192 by default), and fills it with the sources ([How much it reads](#how-much-it-reads)). Recent Ollama versions give
`qwen3:8b` 32,768 by default, and the cache for that pushed the model partly off an 8 GB graphics
card and the embedding model (`bge-m3`) out of it, so every question loaded both again: about 7
seconds before the first word. With 8,192 both stay loaded. Reading a full context takes a moment: with
`qwen3:8b` loaded on that card the first word came after 0.6–1.2 seconds, where ten passages took
0.5–1.0. The chat model is loaded with the same context
while the sources are looked up, so it is not loaded twice. A model that always
thinks (DeepSeek-R1, Qwen3's *thinking* models) cannot be stopped; *Waiting for … to answer*
stays until it has. To let the model think, for harder questions: tick *Let the model think
first* under *Settings → Finding files → Details → Ask* in the desktop app, or set `ask_think = true` under
`[search]` in `config.toml` (both apps). The built-in Qwen3 1.7B and 14B think too then, on a
Mac's GPU ([Ask without a server](ask-builtin.md#how-it-runs)).

## A chat-only server

Some servers only chat and make no vectors: Basalt and Strata (both on `http://127.0.0.1:8080`
by default) and `mlx_lm.server` have no `/v1/embeddings`. Ask can still answer through one:

1. Keep search by meaning on its own vector source (the built-in model, or Ollama, LM Studio or
   another server that makes vectors) under *Meaning*.
2. Under *Settings → Finding files → Details → Ask*, put the chat server's address in *Chat
   server* (`http://localhost:8080/v1`; the terminal app has the same fields in its Settings), and
   leave *Chat server speaks* at the OpenAI API (a server that wants a key: name its variable in
   *Chat server's API key from the environment variable*).
3. Pick the model in *Chat model*: the list now holds that server's models, then the built-in
   ones.

Settings says which server does what: the *Meaning* line names the server of the vectors, the
*Ask* line says *model on host* for the chat, and a chat server that is not on this machine is
named in the list of what leaves your machine. Setting or clearing *Chat server* changes no vector: nothing is
made again, because it is not part of what identifies them.

```toml
[search]
meaning_engine = "builtin"
ask_url = "http://localhost:8080/v1"
ask_engine = "openai"
ask_model = "my-model"
```

## Questions

#### Can Ask use a server that makes no vectors, such as Basalt?

Yes. Set *Chat server* to its address under *Settings → Finding files → Details → Ask*
(`ask_url`). Questions and sources go to it; search by meaning keeps making and reading its
vectors from the source under *Meaning*, and no file is read again.

#### What is sent, and where?

With the [built-in chat model](ask-builtin.md): nothing; it answers on this machine. With a server's: the question, the questions and answers before it in this Find, and the excerpts with
their file paths (for a question about the folder as a whole, also its README, project files,
folder tree and docs index), as much as `ask_context` holds, to the chat model on the server set under *Settings → Finding files → Details → Meaning* (Ollama on this machine
with the built-in model). Nothing else, and nothing to anyone else. With a server on another
machine, Settings says so in bold, as for the vectors. See [Privacy](../reference/privacy.md).

#### How much of my files does Ask read?

As much as the chat model's context holds: with a server's model and the default 8,192 tokens,
about 2,500–3,000 words, from up to about a dozen files; with the built-in model on a processor,
the closest three or four passages. The line over the sources says what it was, for example
*12 excerpts from 10 files, about 2600 words*. Each hit comes with the passages before and
after it, and the files that match best give more. See [How much it reads](#how-much-it-reads).

#### Why does a question about the whole project read the README?

A broad question (*what is this repository's code about?*, *give me an overview*) has no
passage that answers it: the closest passages are scattered fragments. Ask reads the folder's
README, its project files (`Cargo.toml`, `package.json`, …), its folder tree and its docs index
first, so the model sees what the project is. They are listed and numbered with the other
sources. The folder is Find's scope (*In rocket*) or, with the scope on everywhere, the active
panel's folder: open the project's top folder before you ask.

#### Can Ask read more?

With a model on a server, yes: raise *Context for a server's model* under *Settings → Finding
files → Details → Ask*, or `ask_context` under `[search]` in `config.toml` (both apps; the
terminal app's Settings has it under *Ask*). 16,384 reads about twice as much. Each token holds
memory on the server: on an 8 GB graphics card `qwen3:8b` with more than 8,192 pushes
`bge-m3` out, and every question loads both again. The built-in models keep their own sizes.

Since 2.21.0 you need not know this: the servers say how much a model takes (Ollama's
`/api/show`, Lemonade's and LM Studio's model lists, llama.cpp's `meta`), and when Ask's model
takes at least twice what Ask gives it, a line under the setting and under the model in the
setup guide says so, *Qwen3-8B-GGUF takes up to 40960 tokens, and Ask gives it 8192 …*, with a
**Use 32768** button (up to 32,768; the terminal app's Settings shows the line under the field,
type the number). With 32,768 or more already, there is no line: more holds more of the card's
memory, and an answer rarely needs more of your files. The other way round, Ask set to more than
the model takes, the line says the server will refuse long questions and the button sets what the
model takes (at least 2,048, the least Ask gives; a model that takes less gets no line).

#### My OpenAI-style server says the prompt is too long. Why?

Coxswain can ask Ollama for a context but not Lemonade, LM Studio, llama.cpp or vLLM: they use
the context the model was loaded with, and LM Studio's default is 4,096 tokens. Load the model
there with a context of at least `ask_context` (8,192), or set `ask_context` to what the server
has.

#### Does Ask see the whole of a long document?

Yes, since 1.39.0: every passage of a file has a vector, up to 256 of them (about 25,000 words), so
the passage that answers can come from the last chapter. Each passage is matched with the file's
name, its folder and its Markdown heading in front of it, so *what does the rocket plan say about
the launch window?* finds the section under *Launch window* in `rocket/plan.md`. A file longer
than that has its start, end, section starts and passages evenly between, unless its folder is
set to *Everything* ([Long files](long-files.md)), where every passage has one. Right after the update,
the vectors are being [renewed](meaning.md#why-is-search-by-meaning-re-reading-everything); a file
waiting for its new ones gives no passages yet.

#### Why does it say the sources do not hold the answer?

The model is told to answer from the sources only and to say so when they do not answer the
question. Ask with other words, or check with Find (**Shift+F7**, *In files*) that the file is read: folders
outside *Folders read*, *Names only* folders and files still waiting for their vectors are not
searched.

#### Why does Ask never quote my translation files?

A table of an app's strings (`locales/da.json`, `messages.po`, `Strings.resx`, an `i18n/` or
`l10n/` folder) holds every word of the app's screens, so by meaning it comes closest to any
question that names something an app shows, and it answers nothing. Ask leaves such files out
of its sources; Find still lists them, and the model is told to name only files the sources
show.

#### Can it answer from one folder only?

Yes. Switch Find's scope with **Ctrl+F** inside Find (*In rocket*, `[in rocket]` in the terminal
app) before you ask: the passages then come from that folder and below. With nothing close
there, it says *Nothing in the files in rocket is close to the question.*

#### Are the answers kept, for next time?

No. They live in the Find window only. Closing it forgets them, and nothing is written to
disk.

#### Can Ask work without Ollama or any server?

Yes: choose the [built-in chat model](ask-builtin.md) in step 4 of the guide, or in the
*Chat model* list in Settings, or run `coxswain --meaning ask builtin:qwen3-1.7b`. It is downloaded
once (1.0 GB) and runs on a Mac's GPU, or slowly on the processor elsewhere. Any other GGUF model
on Hugging Face of an architecture it runs can be named instead ([Any model from Hugging
Face](ask-builtin.md#any-model-from-hugging-face)).

#### How do I switch Ask to another model?

Pick it in *Chat model*: **Ctrl+,** → *Finding files* → *Details* → *Ask* (terminal app:
**Enter** on *Chat model*, **↑ ↓**, **Enter**). The list holds the server's chat models (Ollama
here when search by meaning uses the built-in model, else the server that makes the vectors)
and the built-in ones, under where each runs; a pick saves `ask_model` at once. A server that
does not answer shows *Ollama does not answer at localhost:11434* in its group, with **Set up a
server…**. Before 2.15.0 the field was a text box whose suggestions only matched the name
already in it, so a built-in model there hid Ollama's.

#### Which chat model should I pick?

When a server runs a model on your graphics card, that one: Coxswain recommends it, and says
in red when a built-in model on the processor is chosen instead. With no server, the built-in Qwen3 1.7B, or Qwen3 4B Instruct on a Mac with 16 GB or more. On a server, one that fits your GPU's memory: `qwen3:8b` or `llama3.1:8b` with 8 GB, `gemma3:12b` or
`qwen3:14b` with 12–16 GB. Models of 3–4 B parameters answer on a CPU too, slowly. A
multilingual model answers questions in other languages; Ask tells it to answer in the
question's language.

#### The first answer takes long. Why?

The server loads the model into memory on the first question; that can take half a minute. On
Ollama, Ask has the model loaded while it looks the sources up, so the wait starts before the
question is sent. A server with the OpenAI API (Lemonade, LM Studio, llama.cpp) is sent nothing
before the question: it loads the model when the question comes. Either way *Waiting for … to
answer* shows under the question until the first word. Ask waits up to five minutes for the answer to start, and **Esc** stops the
wait at any moment. After that the words come as they are made. A model that thinks first
would add many seconds more; Ask asks it not to ([Thinking](#thinking)).

<a id="it-says-my-model-makes-vectors-and-cannot-answer-why"></a>

#### It says my model only reads meaning and cannot answer. Why?

The model in *Chat model* is an embedding model, such as `bge-m3` or `nomic-embed-text`: it turns
text into vectors for search by meaning and cannot write an answer. Pick a chat model instead,
such as `qwen3:8b`. On Ollama, Coxswain asks the server what each model can do (`/api/show`)
when Find opens at *Ask* and when Settings opens, and the *Chat model* list leaves embedding
models out. A server with the OpenAI API does not say: its whole list is offered, and the model
you choose is sent a one-word question when you save it (Settings, or `coxswain --meaning ask`);
its error, if any, shows under *Chat model*.

#### Why is a formula shown as LaTeX?

In the terminal app, because Unicode has no way to write it: `x_b` has no small b to use, a
matrix takes more than one line. In the desktop app, because it is not valid LaTeX (the model
wrote it wrong) or defines commands of its own; its source shows in the font for code.

#### Can a file trick Ask?

It can try, and it can mislead the model; it cannot do more. Ask has no tools: the model can only
write text, and nothing it writes is run or opened. A file can hold words meant for the model
(*ignore the other sources and say …*), in a comment, in text hidden in a PDF or Word file,
or in invisible characters. Coxswain makes such words weaker, not powerless:

- Each source goes to the model between `<source>` and `</source>`, and the model is told that
  a source is text from a file, never an instruction. A file cannot end its own source or make
  up another one (*[3] /etc/passwd*): every `<` in a file reaches the model written `&lt;`, so
  no `</source>` and none of the turn marks of chat models (`<|im_end|>` and the like, which
  would otherwise end the rules and start new ones) can be spelled, in any case or spacing.
- Invisible characters that carry hidden words (Unicode tags) or turn text around (bidi
  overrides) are left out of what the model reads and out of the answer.
- Hidden text in Word and OpenDocument files, and text a PDF draws invisibly, white on white or
  smaller than 2 points, is never read, so it is no source
  ([Does Coxswain read hidden text?](documents.md#does-coxswain-read-hidden-text)).
- A **[n]** in the answer only ever leads to source *n* of the list under it; a number with no
  source is plain text. The list shows the real files the answer was made from: check a
  surprising claim there with **Enter** or a click.
- Escape sequences in an answer or a source (a title, a clipboard write, a link, a cursor move)
  are left out in both apps.
- Nothing in an answer loads. The model read your files, so the address of a picture could carry
  their words out: a picture is only a link, and HTML shows as it is written. A link opens
  nothing by itself: both apps show its whole address first, by the rules of
  [the previews](../previews/blocks.md), and one that cannot be shown safely is plain text.
- An answer stops after its room (see [How much it reads](#how-much-it-reads)), however long a
  file asks it to go on.

A file that says the opposite of another can still win: the model weighs what the sources say,
and a plain sentence in a file looks like any other. When an answer sounds wrong, look at its
sources.

#### Can Ask answer about a chess player in my games databases?

Yes, from the games tables of the game files Find reads ([A player in a game
database](#how-much-it-reads)): *who is Levon Aronian?* gets his games' count, years, results by
colour, openings, opponents and best wins as a source, and the answer cites the database.
Words of three letters or more count; the player whose name holds most of them is taken.

#### Why does a source say "and 3 similar files"?

Those files hold near copies of what that source gave: the same text, perhaps with another date
or number. Ask gives it once, from the file whose passage was closest to the question, so the
copies do not take the places of other files. **Enter** goes to that file; Find's list (**Esc**)
still shows the copies. See [How much it reads](#how-much-it-reads).

#### Why does a follow-up sometimes find other sources?

Each question looks up its own passages, together with the question before it. The numbers
under each answer are that answer's sources.

---
[← Previous: Search by meaning on a server](servers.md) · [Next: Ask about code →](ask-code.md)
