[← README](../../README.md) · [Docs index](../README.md) · [Search](README.md)

# Search by meaning on a server: Ollama, Lemonade, LM Studio

The built-in model needs nothing but is slow on a laptop's CPU. If you run
[Ollama](https://ollama.com) or a server with the OpenAI API ([Lemonade](https://lemonade-server.ai),
LM Studio, llama.cpp, vLLM, LocalAI, OpenAI itself), it can make the vectors for
[search by meaning](meaning.md) instead, on its GPU or NPU, with a bigger model.

The guided setup finds the servers on this machine and what their models can do, says which suits
your hardware, and sets it all: [Smart search in a few minutes](setup.md) (**Set up…** in
Settings → *Finding files* or *Overview*, or `coxswain --setup-search`). It has a section per server, with the models to use.

![Settings at Finding files with Details → Meaning open: Meaning with Turn off, Made by Ollama, Server http://localhost:11434 with The server answers under it, Model bge-m3](../screenshots/search-meaning-server.png)

## Contents

- [How to use it](#how-to-use-it)
- [What you see](#what-you-see)
- [What to know](#what-to-know)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## How to use it

| | Desktop app: *Settings → Finding files → Details → Meaning → Made by* | Terminal app |
|---|---|---|
| Ollama on this machine | *Ollama*. The model `bge-m3` (multilingual, 1.2 GB) is suggested; when the server lacks it, **Pull bge-m3 with Ollama** fetches it, with a progress bar | `coxswain --meaning ollama [MODEL]`: `bge-m3` unless named, pulled when missing (*Pulling bge-m3 with Ollama…*) |
| Ollama elsewhere | *Ollama*, *Server* `http://192.168.1.20:11434` | `meaning_url = "http://192.168.1.20:11434"` in `config.toml`, with `meaning_engine = "ollama"` |
| Lemonade, LM Studio, … | *A server with the OpenAI API (Lemonade, LM Studio, llama.cpp …)*, *Server* `http://localhost:8000/api/v1` (Lemonade's), then its *Model* from the list | `coxswain --meaning server URL MODEL`, e.g. `coxswain --meaning server http://localhost:8000/api/v1 nomic-embed-text-v1-GGUF` |
| Back to the built-in model | *Built-in model, on this machine (465 MB once)* | `coxswain --meaning builtin` (downloads the model if it is not there) |

Then turn it on, if it is not: **Turn on** under *Meaning* in the same group, or the level *Names, text and
meaning*. The terminal commands turn it on
themselves. The *Server* field is the base URL: Coxswain adds `/api/embed` for Ollama and
`/embeddings` for the OpenAI API (and `/api/tags` or `/models` to list the models).

## What you see

- Settings asks the server for its models whenever you change the engine or the server, and says
  *The server answers.*, or why not (the error). The *Model* field offers the models it
  listed.
- **A server on another machine gets the text of your files**: the passages that get vectors,
  each with a line naming the file and the two folders it is in, and every question. Settings says
  so, in bold: *The text of your files, with their names and folders, is sent to my-server to get its
  vectors.* A server on `localhost`, `127.0.0.1` or `::1` gets no such warning; nothing leaves the
  machine.
- For the OpenAI API, *API key from the environment variable* names an environment variable (placeholder
  `OPENAI_API_KEY`) whose value is sent as the key. The key itself is never written into
  `config.toml`.
- The status line shows the model in use, `ollama:bge-m3` or `openai:nomic-embed-text-v1-GGUF`, and
  in red the error of a server that does not answer.
- While search by meaning runs on the built-in model on the processor and a server here runs an
  embedding model on the graphics card, *Settings → Finding files* says so in red on the
  *Meaning* line and under *Meaning*: *The built-in model reads meaning on the processor here.
  bge-m3:latest on Ollama runs on your graphics card (…) and reads your files far sooner.*, with
  **Use bge-m3:latest** (every file's meaning is read again: said and asked first). A
  [notice](../panels/notices.md) says it once too ([When it is a poor choice here](ask-builtin.md#when-it-is-a-poor-choice-here)).

## What to know

- **Another model makes them all again.** Vectors of two models cannot be compared, so switching
  model or server replaces every vector, in the background; search by words goes on meanwhile.
  Before it is saved, Settings says what it costs, for example *Changing the embedding model
  re-reads the meaning of 3437 files (about 2 hours on this machine).*, with **Change and
  re-read** and **Keep the current model**; `coxswain --meaning ollama|server|builtin` prints the
  same and asks *Go on? [y/N]*. The time comes from the new model making the vectors of one long
  file. The files are counted in the search store itself, so the question comes when the search
  helper has not answered yet or does not run, and when search by meaning is off but vectors of an
  earlier model are kept. A store that cannot be read is asked about without a number: *…re-reads
  the meaning of all files read for it so far. How many there are cannot be said now.* With no
  vectors stored, or going back to the model they were made with, nothing is read again. The same
  model written another way (`bge-m3` and `bge-m3:latest`), or the same weights under another name
  on Ollama, is no change: the vectors stay. A server that does not answer is not taken for the same
  model: you are asked, and if it stops answering after that, the vectors are kept and not searched
  until it says, or until you choose **Read every file again**.
- **Other weights under the same name** (the model pulled again, or a server elsewhere with its own
  copy) are never mixed with the old ones, and nothing is read again unless you say so: [The model
  changed under its name. What now?](#the-model-changed-under-its-name-what-now)
- **Where the text goes is said before it is saved.** When the new model or address is on another
  machine, or is a cloud model that Ollama here sends on, the question adds *The text of your files,
  with their names and folders, is sent to … to be read for meaning.*, with the host's name
  (`ollama.com` for a cloud model). It is asked for that alone too: with nothing read yet, when
  only *Server* changes, and when you turn search by meaning on with such a server already set, in
  Settings, in both guides and with `coxswain --meaning on`. The buttons are then **Apply** and
  **Cancel**, since nothing is read again.
- **A server that does not answer** pauses search by meaning: Settings (*Meaning has stopped: …*), the terminal app's
  Find and a [notice](../panels/notices.md) (*Search by meaning cannot read what files are about: …*) show
  the error, the files
  wait, and they are done at the next pass once it answers. The same goes for a server that
  answers with an error about itself rather than the file (HTTP 401 or 403 for a key it does
  not take, 404 for a model that is gone, 408, 429 for too many requests, 502, 503 or 504): the pass
  stops at the first one instead of asking again for every file. Only 400, 413, 422 and 500 (an
  input it will not take; some servers answer 500 for one that is too long) skip just that file until the next scan. A search asks the server for
  the question's vector too, so while it is down, meaning hits are missing; word hits are not,
  and the error goes away with the first search it answers again.
- **Prefixes.** Models whose name has `e5` get `query: ` and `passage: ` in front, and
  `nomic-embed` models `search_query: ` and `search_document: `, as those models want.
- **What counts as close** depends on the model: e5 models need a score of 0.77, other models 0.5,
  and always within a tenth of the best hit.
- **To clean up:** *Turn off*, or go back to the built-in model. Coxswain installs nothing on a
  server; a model it pulled goes with `ollama rm bge-m3`.

## Settings and config.toml

Under `[search]`:

| Settings item (*Finding files → Details → Meaning*) | Key | Type | Default |
|---|---|---|---|
| *Made by* | `meaning_engine` | `"builtin"`, `"ollama"` or `"openai"` | `"builtin"` |
| *Server* | `meaning_url` | string | `""`: Ollama on this machine, `http://localhost:11434` |
| *Model* | `meaning_model` | string | `""`: `bge-m3` for Ollama; must be set for the OpenAI API |
| *API key from the environment variable* (OpenAI API only) | `meaning_key_env` | string, a variable's name | `""` |
| *Turn on* / *Turn off* | `meaning` | bool | `false` |

```toml
[search]
meaning = true
meaning_engine = "openai"
meaning_url = "http://my-server:8000/api/v1"
meaning_model = "nomic-embed-text-v1-GGUF"
meaning_key_env = "LEMONADE_KEY"
```

## In the terminal app

`coxswain --meaning ollama [MODEL]`, `--meaning server URL MODEL` and `--meaning builtin` write
the keys and start the helper again; `--meaning server` first checks that the server answers,
with the key `meaning_key_env` names when one is set, as the model lists in Settings do. For
Ollama on another machine, or an API key, use its Settings: **F12** → *Finding files* →
*Meaning* has *Server*, *Model* and *API key from the environment variable*, as in the desktop
app (or edit `config.toml`). A server on another machine is listed under **F12** → *Privacy and
updates* → *What can leave this machine*; see [Privacy](../reference/privacy.md).

## Questions

#### Which model should I pick on a server?

A multilingual embedding model, if your files are in several languages: `bge-m3` is the
suggestion. Any embedding model the server offers works; chat models do not.

#### Does `coxswain --meaning ollama` work with Ollama on another machine?

It talks to Ollama on this machine. For another one, set `meaning_url = "http://192.168.1.20:11434"` under
`[search]` (or use Settings).

#### Is a server faster than the built-in model?

Usually much faster: a GPU or NPU makes vectors for thousands of passages in the time the CPU makes
a few. The helper rests between batches a quarter of the time the server took (with the built-in
model, as long as it took), and waits on battery.

#### Why does Settings say the text of my files is sent somewhere?

The *Server* is not this machine. To make vectors, the server must read the passages, and your
questions. Use a server you trust, or one on `localhost`.

#### My server wants an API key. Where does it go?

In an environment variable; name that variable under *API key from the environment variable*
(`meaning_key_env`). The variable must be set where the search helper starts: in your session, or in
the systemd unit, LaunchAgent or autostart entry when the helper [starts with your session](helper.md). On
macOS Coxswain reads it once and then wipes it from its own environment, so a plugin cannot read
it there ([program plugins](../plugins/programs.md#the-sandbox)); a helper an app starts is handed it over a
pipe. The key goes only to the saved *Server*: the same scheme, host and port. Another address
typed in the setup guide, or whose models Settings lists, is asked without it, so a mistyped host
never sees it. Over `http://` it travels unencrypted, as do your passages: use `https://` for a
server on another machine.

#### Why does switching the model start over?

Vectors of two models cannot be compared. The store remembers which model made them, and when that
changes every file gets new ones. You are asked first, with the number of files and about how long it takes.
Picking `bge-m3:latest` from the list for `bge-m3` is not a switch: Ollama's missing tag counts as
`:latest`, and Ollama's digest of the weights is compared too.

#### The model changed under its name. What now?

`ollama pull` can bring other weights under the name you have, and another server's `bge-m3` need
not be yours. Vectors of the two cannot be compared, so a search with the new weights would find the
wrong files among the old vectors. Coxswain asks Ollama for the digest of the weights at each pass
and every ten minutes, also while reading is paused or waits for an idle machine. An Ollama that
started after Coxswain is asked with the first search it answers; when you have just changed to
another server, within ten minutes, and to another model name, at the next pass. When it is another than the one
your files were read with:

- the vectors are kept as they are, but not searched, and no new ones are made. Search by words goes
  on, and nothing is read again by itself;
- you are told once, in a [notice](../panels/notices.md), and for as long as it lasts on the
  *Meaning* line in *Settings → Finding files*, under *About this* in Find and by
  `coxswain --meaning`: *The model bge-m3 is no longer the one your files were read with: …*, with
  how many files were read;
- **Read every file again** on the *Meaning* line (in the terminal app **Enter** on it), or
  `coxswain --meaning again`, makes the vectors with the new weights, at once and at full
  speed, on battery too. It ends a [pause by hand](idle-reading.md#pause-it-by-hand). Do it now or
  later. When no search helper answers, it says that background reading is not running, and a pause
  stays;
- when the server has the old weights again, or you go back to the server that has them, the
  vectors are searched again and nothing is made anew.

![Settings, Finding files, in the desktop app: the Meaning line says in red that the model bge-m3 is no longer the one the files were read with, beside the button Read every file again](../screenshots/search-model-changed.png)

A server with the OpenAI API gives no digest, so there a model that changed under its name is not
noticed: after changing it yourself, use *Delete what was read* in Settings, which has every file read again.

#### My server refuses to say which weights it has. Do I wait for ever?

No. After a change to another model name or another server, Coxswain compares the weights through Ollama's list
(`/api/tags`), and a proxy may refuse that with HTTP 401 or 403 while the model itself works. What
was read is then kept and not searched, and the *Meaning* line says that the server does not say
whether this is the model your files were read with. **Read every file again** (or `coxswain
--meaning again`) goes on without the comparison: every file is read again with the new model.

#### Why were all my files' vectors made again with an Ollama model?

Once, after the update that brought this repair. Before 2.37.1, a store that went from an Ollama
model to the built-in model (or an OpenAI-style server) and back kept Ollama's digest of the
weights all the while, so the vectors made in between stayed when the Ollama model came back:
two models' vectors in one store, and search by meaning and Ask found little or nothing. No row
says which model made it, so every store whose model is an Ollama model gets all its vectors
made again, once, in the background. Files are not read again, only their vectors are made
again, except long files and files kept whole ([What is read again](long-files.md#what-is-read-again)),
whose passages are cut from the file once more. Each file keeps its old vectors until its new
ones are made, so search by meaning and Ask find what they found before while the renewal runs;
a file on a share or a disk that is not mounted then keeps them until it is back.
With Ollama stopped (it also turns your question into a vector) or search by meaning off they
find nothing, as before, but nothing is lost: once Ollama answers again they find at once, not
only after the renewal. Both apps say it once: *Search by meaning makes its
vectors again, so that no other model's are left among them: 23,088 files, about 3 hours on this
machine. Until then the old ones are used*. Find's footer shows the files to go, as in a
[renewal](meaning.md#why-is-search-by-meaning-re-reading-everything). A store of the built-in
model or an OpenAI-style server keeps its vectors.

#### Why does it say a server would be faster, and how do I stop it?

Coxswain looks at the graphics card and at the servers that answer on this machine. When the
built-in models run on the processor, no server answers and a card could do much better, a tip
says so: *A local Ollama would run the built-in models on NVIDIA GeForce RTX 4070, much faster*.
It stays until you silence it. Coxswain installs nothing: you copy the line and run it yourself.

| Where | Desktop app | Terminal app |
|---|---|---|
| Find, under the Ask row | The tip, the install line with **Copy**, **Settings**, and **×** to silence it. With the cursor on the tip, **Delete** silences it too | The tip, then *Enter: Copy · Del: not again*. **Enter** copies the install line, and the status line shows it |
| *Settings → Finding files* | On the *Ask* or *Meaning* line and in that group under *Details*: the whole text, **Copy** and *Don't show again* | A row in the group *Ask* or *Meaning* with *[Copy]*. **Enter** copies the line, **Delete** silences the tip |
| *Settings → Overview → What's new* | Once. **Show me** opens the setting and leaves the tip in Find; **Dismiss** silences it | Once, in the status line; that does not silence it |

On Windows there is no line to copy: the text in Settings names the download page.

The tips about a larger model on a Mac, a stronger model for search by meaning and a model for
code are silenced and shown again in the same way; their button is **Use …** instead of **Copy**.
The tip about search by meaning stands in Find under *About this* and opens Settings, because
another model reads every file's meaning again, which is asked first.

**To see a silenced tip again:** Settings keeps it listed for as long as it holds, marked
*(Silenced)*. Press *Show again* (terminal app: **Delete** on its row), and Find shows it again
too. Silenced tips are kept in `state.json`, not in `config.toml`, for both apps. A different tip
(a new card, another model) is shown even after you silenced the last.

A red line is no tip: it says that the model chosen is slow here, and it goes when you choose
another ([When it is a poor choice here](ask-builtin.md#when-it-is-a-poor-choice-here)).

![The desktop app's Find window in Nord with the question when does flight 8 launch, on a machine with an AMD Radeon RX 7800 XT and no model server: under the row Ask: "when does flight 8 launch" the line Qwen3 1.7B is slow here, on the processor with Settings, then the tip A local Ollama would run the built-in models on AMD Radeon RX 7800 XT, much faster, its install line curl -fsSL https://ollama.com/install.sh | sh with Copy, Settings and the × that silences it; the hits in files below](../screenshots/model-advice-find.png)
![Settings at Finding files in Nord, twice: on the Ask line (Qwen3 1.7B, built in) the red line that it runs on the processor, then the tip that a local Ollama would run the built-in models on the graphics card, its install line with Copy and Don't show again; below, the same line after Don't show again, marked (Silenced) with Show again](../screenshots/model-advice-settings.png)

#### Is the model in a tip always quicker?

No. Ollama on a graphics card is much quicker than the built-in models on the processor. On a
Mac the built-in models use the GPU already, so a server's larger model gives better answers,
and only a mixture of experts is quicker as well; the tip says which of the two it is
([On a Mac](ask-builtin.md#on-a-mac-a-tip-when-a-server-has-more)). A server that answers is used
as you set it: a tip never changes a setting by itself.

#### Which servers does Coxswain find by itself?

Ollama (port 11434), Lemonade (13305, or 8000), LM Studio (1234), Jan (1337), llama.cpp or
LocalAI (8080) and any server with the OpenAI API on 8000. Others that answer on one of these
ports are found too, under the name of the server that port belongs to:

| Server | Found at | Shown as | Makes vectors |
|---|---|---|---|
| LM Studio with its MLX engine (Mac) | 1234 | LM Studio | Yes, with an embedding model |
| [oMLX](https://github.com/jundot/omlx) (Mac) | 8000 | OpenAI API | Yes, `/v1/embeddings` |
| [`mlx_lm.server`](https://github.com/ml-explore/mlx-lm/blob/main/mlx_lm/SERVER.md) (Mac) | 8080 | LocalAI | No |
| [Strata](https://github.com/Niko1221/Strata/blob/main/docs/AI_REFERENCE.md) | 8080 | Strata | No |
| [Basalt](https://github.com/jesdga95/basalt/blob/main/docs/api.md) (NVIDIA Blackwell) | 8080 | Basalt | No |

MLX is Apple's framework and not a server, so a Mac needs one of these servers to use it. Strata
and Basalt list their models at `/v1/models` and answer llama.cpp's `/props`; they are shown by
name when that answer or the model list says who they are, else as llama.cpp (this is not yet tried against
a running Strata or Basalt). A
server that makes no vectors serves Ask only: put its address in *Chat server* under *Settings →
Finding files → Details → Ask* ([A chat-only server](ask.md#a-chat-only-server)); search by
meaning keeps its own vector source. A server on another port is given by its address under *A
server with the OpenAI API*. No tip advises Strata, Basalt or an MLX server by speed: nobody has
measured them against the built-in models here. A Mac with 32 GB or more and no server is told
only that a server with MLX runs larger models ([On a Mac](ask-builtin.md#on-a-mac-a-tip-when-a-server-has-more)).

#### The server was off for a while. Do I have to do anything?

No. Files wait while it does not answer, and are done once it does.

#### Why is there no "Delete the model" button for a server?

The model lives on the server, not in Coxswain. Remove it there, for example `ollama rm bge-m3`.

---
[← Previous: Long files: sample or everything](long-files.md) · [Next: Ask →](ask.md)
