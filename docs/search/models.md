[← README](../../README.md) · [Docs index](../README.md) · [Search](README.md)

# Built-in models: where they are, and freeing them

Coxswain downloads a model only when you choose one: the embedding model for
[search by meaning](meaning.md) (multilingual-e5-small, 465 MB) and the chat models for
[Ask without a server](ask-builtin.md) (the suggested Qwen3 1.7B, 4B Instruct, 14B, and any GGUF
model you name from Hugging Face), and Whisper's models for [transcripts of speech](transcripts.md). They live in the cache
folder, and the [search helper](helper.md) loads the one in use when it is needed. *Built-in
models* lists every one on the disk, with what is left over: an unfinished download, or a model
of an older version that a new release replaced. You see where each is, whether it is loaded and
where it runs, and you can unload it, delete it, or delete everything not in use.

Whisper's models for [transcripts of speech](transcripts.md) share one entry, *Whisper*, *for
transcripts of speech*, in use while *Transcribe speech with Whisper* is on; deleting it turns
that off (*Whisper's models are deleted, and Transcribe speech is off. Turned on again, it
downloads the model again.*).

Models a server runs (Ollama, Lemonade, LM Studio) are not listed: the server keeps and loads
them itself (`ollama list`, `ollama rm`).

![Settings → Finding files → Details → Built-in models in the desktop app: Qwen3 14B, in use, for Ask · 8.4 GB · in use · not loaded · last used 2026-10-07, with its folder, Show in panel and Delete; multilingual-e5-small, for search by meaning · 465 MB · not in use; Qwen3 1.7B, an unfinished download · 977 KB · not in use; Qwen3 14B, an older version · 2.9 MB · not in use; then Delete all not in use (469 MB)](../screenshots/settings-models.png)

## Contents

- [What it shows](#what-it-shows)
- [Where to find it](#where-to-find-it)
- [Unload, delete, delete all not in use](#unload-delete-delete-all-not-in-use)
- [Deleting the model in use](#deleting-the-model-in-use)
- [On the command line](#on-the-command-line)
- [Where models come from](#where-models-come-from)
- [The terminal app and the desktop app](#the-terminal-app-and-the-desktop-app)
- [Questions](#questions)

## What it shows

One entry per folder in the cache folder's `models` folder, those in use first:

| Part | Example | Says |
|---|---|---|
| Name | *Qwen3 14B*, *multilingual-e5-small*, *BAAI/bge-small-en-v1.5@1a2b3c4d* (a model for the vectors you named), *org/whisper/ggml-small.bin*, *Qwen3-4B-Instruct-2507-Q4_K_M (unsloth/Qwen3-4B-Instruct-2507-GGUF)* | The model (one you named: its file and repository); a leftover by the model it was |
| What it is for | *for Ask*, *for search by meaning*, *for transcripts of speech*, *an unfinished download*, *an older version*, *not one of Coxswain's models* | Leftovers are never in use |
| Size | *8.4 GB* | On the disk, all its files |
| In use | *in use* / *not in use* | `ask_model` names it, or search by meaning is on with the built-in model, or (*Whisper*) `[search] whisper` is on |
| Loaded | *loaded on the CPU, about 8.4 GB of memory*, *loaded on the GPU (Metal)*, *not loaded* | Whether the search helper holds it now, and where |
| Last used | *last used 2026-10-08*, *not used yet* | When it was last loaded or asked |
| Folder | `~/.cache/coxswain/models/qwen3-14b-a04a82c4`; one you named: `hf--owner--repository--file.gguf--` (`hfe--owner--repository--` for the vectors' model, `hfw--owner--repository--file.bin--` for Whisper) and eight characters of its revision | With **Show in panel** (desktop) or **Enter** (terminal) |

The memory is about the size of the model's weights; a chat model holds a little more for the
question it reads. A chat model is let go by itself five minutes after its last answer.

## Where to find it

| App | Where |
|---|---|
| Desktop app | **Ctrl+,** → *Finding files* → *Details* → *Built-in models* (or `coxswain-gui --settings=models`). Each model has its line, its folder with **Show in panel**, **Unload now** (a chat model that is loaded) and **Delete**; **Delete all not in use (8.4 GB)** under the list |
| Terminal app | **F12** (or *Settings* in **F9**) → *Finding files*, the *Built-in models* heading near the end (or `coxswain --settings=models`). One row per model: its name, then its line. The bottom line names the folder and the keys: *Enter: show its folder · Delete: delete it · U: unload it*, and on a model you named from Hugging Face *· N: download a newer version*. The last row is **[ Delete all not in use (8.4 GB) ]** |
| Both apps | The same models are rows of [Disk use](../reference/disk-use.md) (Settings → *Privacy and updates*), beside everything else Coxswain keeps on the disk, with the same **Delete** (*Clear* there) |
| Command line | `coxswain --models` ([below](#on-the-command-line)) |

## Unload, delete, delete all not in use

| Action | Desktop app | Terminal app | Does |
|---|---|---|---|
| Show its folder | **Show in panel** | **Enter** on its row | Settings closes; the active panel opens the folder |
| Unload now | **Unload now** | **U** on its row | The helper lets the chat model go at once: *Qwen3 14B is unloaded: its memory is free.* The next question loads it again. While it answers, the answer goes on: *Qwen3 14B is answering: it is unloaded once the answer is done.* The embedding model stays loaded while search by meaning uses it: *It stays loaded while search by meaning uses it.* |
| Delete | **Delete** (the one in use says what follows and takes a second click: *Click again to delete Qwen3 14B*) | **Delete** on its row (the one in use asks: *Qwen3 14B is in use. Delete it anyway? Ask then uses Qwen3 4B, built in. Enter deletes it, Esc keeps it*) | The folder goes: *Deleted Qwen3 14B: 8.4 GB freed.* A chat model is unloaded first |
| Download a newer version (a model you named from Hugging Face) | **Download a newer version** | **N** on its row (it runs `coxswain --models update` on the plain terminal) | Asks the Hub for the file's newest revision. A newer file goes into a folder of its own and is used from then on: *A newer version of … is downloaded and used; the older one stays under Built-in models until you delete it.* The older one is listed as *an older version*. A model for the vectors is the exception: its newer version is downloaded beside the one in use and **not** used, since using another model makes every file's vectors again; you choose it in Settings, which asks first (*A newer version of … is downloaded beside the one in use. Nothing is read again: …*) The same file: *… is the newest version already: nothing was downloaded.* Nothing is ever checked by itself ([Any model from Hugging Face](ask-builtin.md#any-model-from-hugging-face)) |
| Delete all not in use | **Delete all not in use (size)** | **Enter** on **[ Delete all not in use (size) ]** | Every model not in use goes, leftovers included: *Deleted 2 not in use: 9.4 GB freed.* |

## Deleting the model in use

You are asked first, and the question says what follows. Until you say yes, nothing is deleted and
no setting changes. The desktop app shows it under the model, in *Disk use* on its row, and under
*Meaning* below **Delete the model**. `coxswain --meaning delete` (the embedding model) and
`coxswain --meaning ask delete` (every built-in chat model) ask the same way. A
server's model never takes over by itself, since it would be sent the text of your files; you
choose one in Settings:

| Deleted | What follows | The question says |
|---|---|---|
| Ask's built-in chat model | Ask takes another built-in chat model that is downloaded, else Ask is off | *Ask then uses Qwen3 4B, built in.* or *Ask is then off until you choose another model.* |
| The built-in model for code questions, when Ask has another | Ask's own model answers them. When that is a model on another machine, or a cloud model that Ollama here sends on, the question says where the code then goes | *Questions about code then go to Qwen3 4B, built in.* or *Questions about code then go to gemma4:cloud. Your questions and the passages closest to them are sent to ollama.com.* |
| *Whisper*, while transcribing is on | *Transcribe speech with Whisper* (`[search] whisper`) is turned off; the transcripts made stay | *Transcribe speech is then off.* |
| The embedding model, while search by meaning uses it | Search by meaning is off, and Ask with it, until you choose a model; the vectors made so far are kept | *Search by meaning, and Ask with it, is then off until you choose a model. What was read is kept: with the same model it goes on from there, with another every file is read again.* |

## On the command line

```sh
coxswain --models                     # the list
coxswain --models delete qwen3-14b    # one, by its id, its name or the folder's name
coxswain --models delete unused       # everything not in use, leftovers too
coxswain --models update NAME         # a newer version of a model named from Hugging Face
```

`coxswain --models` prints each model's folder name, its name, its line and its folder, then
*Delete all not in use (8.4 GB): coxswain --models delete unused* when there is something to
free. Deleting the one in use asks *Qwen3 14B is in use. Delete it anyway? Ask then uses Qwen3 4B, built in.
[y/N]*; anything but yes (**y**) leaves the model and the settings as they were. A name that matches nothing: *No built-in model is called …: coxswain --models
lists them.*, with exit status 1. It works in the desktop app's package too, as `coxswain` is the
terminal app.

## Where models come from

The built-in models come from Hugging Face: a suggestion at a pinned revision, a model you named at
the newest revision when you download it, with the sizes and SHA-256 the Hub lists for it then
(written down beside it in `coxswain-model.json`). Every file is checked
against its SHA-256 before it is used, so any server that serves the same bytes is as safe as
Hugging Face itself. Where a network blocks `huggingface.co`, name another one:

| Way | Where | Does |
|---|---|---|
| *Model mirror* | Desktop app: **Ctrl+,** → *Privacy and updates* → *Model mirror*. Terminal app: **F12** → *Privacy and updates* → *Model mirror*. Or `coxswain --settings=model_mirror` | The address of your organisation's Hugging Face mirror or proxy, for example Artifactory or Nexus (`[search] model_mirror`). Saved at once; the next download uses it |
| `HF_ENDPOINT` | The environment variable that Hugging Face's own tools read, set where Coxswain starts | Used when *Model mirror* is empty. Neither set: `https://huggingface.co`. A line at *Model mirror* says when it is used: *The HF_ENDPOINT variable is set: models are downloaded from …*. Whisper's model is fetched by the [search helper](helper.md), which has not your shell's variables when the system starts it: the app hands it the address with your request to transcribe, and the helper keeps it in its store (`search.db`, yours alone to read; a login in the address too) for the files that wait. When two apps ask, the last one's counts |
| By hand | The model's folder (*Show in panel* above) | Put the files there yourself, for a machine with no network: each file by its name and size, from any source |

*What can leave this machine* (Settings → *Privacy and updates*) names the mirror instead of
`huggingface.co` while it is set, and a mirror on this computer says *(this machine)*. The offers to download name
the host too: *Download the built-in model (465 MB, huggingface.co)*. A file that is already in the folder with the right size is read
and checked against its SHA-256 when a download runs, and kept only when it matches: one that
does not match is left where it is, and the download stops saying *… is not the file expected
(SHA-256 …). Delete it to download it again.* The check runs when a download runs, that is when
at least one file of the model is missing; a folder that holds every file at its right size is
taken as it is.

A download that fails names the host: *Could not download from huggingface.co: … If this network
blocks huggingface.co, set a mirror in Settings → Privacy and updates → Model mirror (or the
HF_ENDPOINT variable).* A mirror that fails says *Could not download from the mirror …*. The cause
may be a page the network sent in place of the file (*… is not the file expected*) or a
connection that broke off. A mirror's address must start with `https://` or `http://` and hold no
`?` or `#`: another one is refused as you enter it, and says why. A mirror that needs a login
takes it in the address (`https://user:token@host`). It is kept in `config.toml` as written, and
the *Model mirror* field shows it, as it is where you edit it; everywhere else (*What can leave
this machine*, the offers, messages) only the host is named. A `config.toml` with such a login is
saved readable by you alone; without one, a save keeps the permissions the file has, and a new
one is readable by you alone. Use a token that can only read. A redirect from an `https://` mirror to plain `http://` is refused.

## The terminal app and the desktop app

Both list the same models from `coxswain_core::models` and ask the same helper what is loaded.
The desktop app shows the folder with a **Show in panel** link and asks for a second click on
the model in use; the terminal app uses keys on the row and asks on its bottom line. Only the
terminal app has `coxswain --models`. The list is what is on the disk, so its only `config.toml` key is
`model_mirror` ([above](#where-models-come-from)); and deleting the model in use changes `ask_model`, `ask_code_model`,
`meaning` or `whisper` as the table above says.

## Questions

#### Where are the built-in models kept?

In the `models` folder of the cache folder: `~/.cache/coxswain/models/` on FreeBSD, the other BSDs, illumos and Linux,
`~/Library/Caches/coxswain/models/` on a Mac, `%LOCALAPPDATA%\coxswain\models\` on Windows.
`coxswain --paths` prints it as *models*. Each model has a folder of its own, named after it and
the first eight characters of the revision it was downloaded at (`qwen3-1.7b-d7f544ee`).
*Settings → Finding files → Details → Built-in models* shows each folder with **Show in panel**
(desktop) or **Enter** on its row (terminal).

#### How do I free the disk space?

**Delete** on a model, or **Delete all not in use**, which also takes unfinished downloads and
older versions. In the terminal app, **Delete** on its row in Settings, or
`coxswain --models delete unused`. The models are only downloaded again when you choose them.

#### How do I free the memory now?

**Unload now** on the chat model (desktop), **U** on its row (terminal). It is let go by itself
five minutes after the last answer anyway. The embedding model stays loaded while search by
meaning is on; turn search by meaning off, or choose a server for it, to free it.

#### What happens when I delete the model in use?

You are asked first, and told what follows ([the table](#deleting-the-model-in-use)). Ask takes
another built-in chat model you have, else it turns off. Search by meaning turns off and keeps the
vectors it has: download the same model again and it goes on from there. A server's model is never
taken by itself: choose it in Settings, or in the setup guide.

#### What is "an older version" or "an unfinished download"?

A new release can pin a newer revision of a model: it is downloaded into a new folder, and the
old folder stays until you delete it. A download that was cancelled or broke off leaves an
unfinished folder (files ending in `.part`). Neither is ever in use, so *Delete all not in use*
takes them.

#### Why is my Ollama model not listed?

Ollama, Lemonade and LM Studio keep their own models; Coxswain does not download or delete
them. Use the server's own list (`ollama list`, `ollama rm qwen3:8b`).

#### huggingface.co is blocked on my network. Can I still get the models?

Yes. Enter a Hugging Face mirror's address in *Settings → Privacy and updates → Model mirror*
(`[search] model_mirror`), or set `HF_ENDPOINT` where Coxswain starts. Every file is still
checked against its SHA-256. Or put the files in the model's folder yourself
([Where models come from](#where-models-come-from)). The failed download's message names the host
and says so.

#### Does deleting a model send anything anywhere?

No. Only choosing a built-in model again downloads it, from huggingface.co or your model mirror.

---
[← Previous: Ask without a server](ask-builtin.md) · [Next: The search helper →](helper.md)
