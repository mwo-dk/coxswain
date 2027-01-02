[← README](../../README.md) · [Docs index](../README.md) · [Search](README.md)

# Smart search in a few minutes

Coxswain finds files four ways: by **name**, by the **words** inside them, by what they are
**about**, and by answering a **question** about them. The first works from the start; the
other three need a little setting up. The guided setup does it with you, in both apps. It finds
the model servers on your machine, says what suits your hardware, and asks before it downloads
anything.

![The desktop app's Set up smart search window in Nord on a machine with an AMD graphics card and no model server: 1. Search inside files on, 210 files read so far; 2. This machine: AMD Radeon RX 7800 XT (16 GB), 63 GB of memory, the line that Lemonade runs models on AMD's NPU and Radeon graphics, The built-in model (465 MB download, on the CPU; nothing leaves the machine) chosen and marked recommended, under it This machine has AMD Radeon RX 7800 XT, but no model server answers … a local Ollama would run them on the graphics card with ROCm / Vulkan, much faster, with its install line and Copy, then the field for a server elsewhere with Look and Look again; 3. multilingual-e5-small with Download the built-in model (465 MB, huggingface.co); 4. Ask: Qwen3 1.7B, built in, slow here, with Download Qwen3 1.7B (1.0 GB, huggingface.co) and use it, the estimate for this processor (too slow to recommend) and Skip Ask for now; 5. Speed](../screenshots/setup-guide.png)
*The guide on a machine with an AMD graphics card and no model server: the built-in model is recommended for now, the guide says a local Ollama would use the card and gives its install line, and Ask offers the built-in chat model with an estimate for this processor.*

## Contents

- [What each part does](#what-each-part-does)
- [What to use on your machine](#what-to-use-on-your-machine)
  - [A graphics card and no server](#a-graphics-card-and-no-server)
- [Starting the guide](#starting-the-guide)
- [The steps](#the-steps)
- [Servers one by one](#servers-one-by-one)
- [Is it using the graphics card?](#is-it-using-the-graphics-card)
- [Keep reading in the background](#keep-reading-in-the-background)
- [Where your data goes](#where-your-data-goes)
- [Settings and config.toml](#settings-and-configtoml)
- [Questions](#questions)

## What each part does

| Part | What you get | What it needs |
|---|---|---|
| Names | Every file and folder on the machine by name, in milliseconds | Nothing; always on |
| [Text in files](text.md) | Files whose text has your words: PDFs, Word, mail, notes, code | *Words inside files* (on by default). Coxswain reads your files in the background and keeps the text in a store on this machine |
| [Meaning](meaning.md) | Files *about* what you type, whatever words they use, in any language. *a dessert with apples* finds `apple-cake.md`, and a Danish question finds an English report | A model that turns every passage into a **vector** (numbers for what it means): the built-in one, or a [model server](servers.md) |
| [Ask](ask.md) | An answer to a question, written from the closest passages of your files, with numbered sources | Meaning, and a **chat model**: the [built-in one](ask-builtin.md) or one on a model server |

A model server is a program on your machine (or one you run elsewhere) that runs AI models:
Ollama, Lemonade, LM Studio, llama.cpp's server, Jan, LocalAI or vLLM. Coxswain treats them all
the same. With a graphics card or an NPU, a server makes vectors many times faster than the
built-in model, which runs on the processor (or, on a Mac with Apple Silicon, on its GPU; the guide says which).

## What to use on your machine

The guide detects the hardware and recommends one of these. It says why in one line.

| Your machine | Server | Vectors | Ask | Why |
|---|---|---|---|---|
| **FreeBSD**, any card (NVIDIA, AMD, Intel) | Ollama with Vulkan (`pkg install ollama`) | `bge-m3` | `qwen3:4b` | FreeBSD's Ollama is built with Vulkan, not CUDA or ROCm |
| **NVIDIA**, 8 GB (e.g. RTX 4070) | Ollama with CUDA | `bge-m3` | `qwen3:8b` | CUDA is Ollama's quickest path; both models fit in 8 GB together |
| NVIDIA, 16 GB or more | Ollama with CUDA | `bge-m3` | `qwen3:14b` | More memory, a better model for answers |
| NVIDIA, 6 GB or less | Ollama with CUDA | `bge-m3` | `qwen3:4b` | A small model still fits next to the vectors |
 or a **Radeon** card | Lemonade | its embedding model (`nomic-embed-text-v1-GGUF`) | `Qwen3-8B-GGUF`, or a Hybrid/NPU model | Lemonade runs models on AMD's NPU and Radeon graphics, which Ollama mostly does not |
| AMD with less than 32 GB and no NPU | Lemonade | as above | `Qwen3-4B-GGUF` | The Radeon in a Ryzen shares the system's memory |
| **Intel Arc** card (Linux, Windows) | Ollama with Vulkan | `bge-m3` | `qwen3:4b`; on Windows, where its memory is read, `qwen3:8b` with 8 GB and `qwen3:14b` with 16 GB | Ollama's Vulkan backend runs on Intel cards |
| **Intel graphics** in the processor, Arc or Xe class (Iris Xe, Arc in a Core Ultra, Tiger Lake and newer) | Ollama with Vulkan, told to use them (`OLLAMA_IGPU_ENABLE=1`) | `bge-m3` | `qwen3:4b`, or `qwen3:8b` with 8 GB or more of memory for them (never larger) | They share the processor's memory, but measured on a Core Ultra, `qwen3:8b` on them wrote 10 tokens a second and read a prompt at 340, where the built-in 4B model on the processor does about 4 and 6 |
| **Intel graphics** in the processor, older (HD, UHD of Haswell to Ice Lake) or with less than 4 GB to borrow | none | the built-in model (465 MB to download) | as for the processor alone | Their Vulkan driver is poor and their speed was not measured, so no server is advised |
| **Apple silicon**, no server running | none | the built-in model, on the GPU through Metal (465 MB to download) | the [built-in chat model](ask-builtin.md) on the GPU: Qwen3 14B with 32 GB or more (8.4 GB), Qwen3 4B Instruct with 16 GB or more (2.3 GB), else Qwen3 1.7B (1.0 GB) | Nothing to install, nothing leaves the machine; the GPU makes it quick |
| **Apple silicon**, 16 GB, with a server | Ollama or LM Studio | `bge-m3` | `qwen3:8b` | Both use the GPU through Metal |
| Apple silicon, 32 GB or more, with a server | Ollama or LM Studio | `bge-m3` | `qwen3:14b` | Half the shared memory can go to the model |
| **Processor only**, or no server | none | the built-in model (465 MB to download) | none; the built-in Qwen3 1.7B (1.0 GB) is offered with [an estimate](ask-builtin.md#the-estimate-for-this-processor), and recommended only when it has its first word within 10 s | The built-in models need nothing installed; a chat model on a processor takes from a few seconds to a minute or more before its first word |

When a server is already running, the guide recommends that one if it suits the machine. If it
does not, it recommends the running server with models for both vectors and answers. Every server
it finds is listed and you can pick any of them. When no server answers, *The built-in model* is
chosen and marked **recommended**, on every machine.

### A graphics card and no server

The built-in models run on the processor everywhere but on a Mac: they cannot use an NVIDIA,
AMD or Intel graphics card. So when the machine has one, with 4 GB of its own memory or more
(or its memory is not known), and no model server answers, the guide says under the machine line,
instead of *No model server answers on this machine*:

*This machine has NVIDIA GeForce RTX 4070, but no model server answers, so search by meaning and
Ask run the built-in models on the processor. A local Ollama would run them on the graphics card
with CUDA, much faster: install it, then look again in Set up smart search. Install: curl -fsSL
https://ollama.com/install.sh | sh*

What it names follows the system and the card:

| System | Backend named | How to get Ollama |
|---|---|---|
| FreeBSD | Vulkan, for every card and for the Radeon in a Ryzen (FreeBSD has no Lemonade) | `pkg install ollama` |
| Linux | CUDA (NVIDIA), ROCm / Vulkan (AMD), Vulkan (Intel) | `curl -fsSL https://ollama.com/install.sh \| sh`, Ollama's own installer |
| Windows | CUDA (NVIDIA), ROCm / Vulkan (AMD), Vulkan (Intel, the graphics in an Intel processor too); the GPU in a Ryzen is Lemonade's | The download page, `https://ollama.com/download/windows` |

The other BSDs and illumos get no line: Ollama names no build for them. Nor does a Mac: the
built-in models use its GPU through Metal already (and Ollama on an Intel Mac uses the
processor too). The desktop app adds **Copy** for the command, the terminal app prints it; Coxswain
never runs it and downloads nothing. After installing, press **Look again** (desktop) or run
`coxswain --setup-search` again (terminal), and pick Ollama in step 2.

The same line is a notice once, while search by meaning or Ask uses a built-in model: in the
terminal app's status line, and in the desktop app under *Settings → What's new*, with **Copy**
and a link to *Finding files → Details → Meaning* ([notices](../panels/notices.md)).

On a Mac with no Ollama or LM Studio, the line under the machine reads *Apple silicon with 64 GB
of shared memory and no model server: the built-in model makes the vectors on its GPU (Metal),
with nothing to install, and nothing leaves the machine. Ask can use the built-in chat model on
the GPU too, or stay off.* One click on **Download the built-in model (465 MB, huggingface.co)** is all step 3
needs, and one on **Download Qwen3 14B (8.4 GB, huggingface.co) and use it** all step 4 needs (with 16 to 31 GB,
**Download Qwen3 4B Instruct (2.3 GB, huggingface.co) and use it**).

## Starting the guide

| App | How |
|---|---|
| Desktop app | **Ctrl+,** → **Set up…** in *Overview* or *Finding files*; or in *Finding files* a level that needs a model, or the **Set up…** button on the *Meaning* or *Ask* line of the status. Or the *set it up* link that Find shows when Ask or meaning is not set up (**Ctrl+F7** opens Find at Ask) |
| Terminal app | `coxswain --setup-search` in a terminal. It asks step by step: a number chooses, **Enter** takes the default (marked `*`), **s** skips, and a yes/no question wants **y** |

Find's hints say where to start. In the desktop app: *Ask your files a question · choose a chat
model*, with *set it up*. In the terminal app:
*Set it up step by step: coxswain --setup-search*.

## The steps

Each step says what it does and how it stands now, and you can skip any of them. In the desktop
app all steps are on one page; the terminal app asks them in order.

1. **Search inside files.** On or off. **Turn it on** starts reading; the count of files read so
   far follows.
2. **Where the vectors come from.** First the machine: *This machine: NVIDIA GeForce RTX 4070
   Laptop GPU (8 GB), 63 GB of memory.*, with the recommendation's one line under it. Then every
   server that answered, for example *Ollama at http://localhost:11434: 2 models for vectors, 2
   for answers*, with **recommended** on the one that suits. *The built-in model* is listed last.
   For a server on another machine, type its address (`http://192.168.1.20:11434`) and press
   **Look**; a server elsewhere is marked in bold: *The text of your files is sent to … to get its
   vectors.* **Look again** asks once more, after you have started a server.
3. **The model for the vectors.** Only models that make vectors are listed. Chat models are left
   out. The suggestion is `bge-m3` (or the server's `nomic-embed-text`). When it is not on the
   server, **Download bge-m3** fetches it (Ollama and Lemonade), with a percentage. **Use** saves
   it. When files already have vectors from another model (kept while search by meaning is off
   too), Coxswain first says *Changing the
   embedding model re-reads the meaning of 3437 files (about 2 hours on this machine)*, with
   **Change and re-read** and **Keep the current model**. For a server on another machine or a
   cloud model it also says where the text of your files is sent, and asks for that alone when
   nothing has been read yet (**Apply** and **Cancel** then). With the built-in model:
   **Download the built-in model (465 MB, huggingface.co)**, or **Use the built-in model** once it is there. When
   the settings name [another model from Hugging Face](meaning.md#another-model-by-name) that is not
   there, the first press only says its size and the server on the button, and a second press
   downloads it. The download shows *Downloading: 42 %*; when it is done, search by meaning and search inside files
   are turned on, the step reads *Search by meaning is on, with the built-in model…*, and step 2's
   heading shows *the built-in model*. A download that fails says why in red under the button (no
   network, a proxy that blocks huggingface.co, a full disk); press the button again to go on.
4. **Ask: the chat model.** Optional; nothing blocks the steps after it. One list: the
   server's chat models under *On Ollama at localhost:11434* (the server chosen in step 2, or
   Ollama here with the built-in vectors), and the [built-in chat models](ask-builtin.md) under
   *Built in · on the CPU*: *Qwen3 1.7B, built in (1.0 GB download, on the CPU; nothing leaves
   the machine)*, *Qwen3 4B Instruct, built in (2.3 GB …)* with 16 GB of memory or more and
   *Qwen3 14B, built in (8.4 GB …)* with 32 GB or more: suggestions for the machine, never forced.
   Any other GGUF model on Hugging Face can be named in Settings instead ([Any model from Hugging
   Face](ask-builtin.md#any-model-from-hugging-face)); a model you named and downloaded is listed
   here too. **Recommended** goes to a server's model
   when the server runs its models on the graphics card: it beats any built-in model on the
   processor, which then says *slow here*. Without one, the built-in model for this machine is
   recommended when it suits it: always on a Mac's GPU, on a processor only when it is quick
   enough. Ask's model as set stays chosen, unless it is slow here: then the recommended one is.
   Under the list, on a processor: *On this processor: about 74 s to the first word, then 7.4
   words a second (too slow to recommend; a model server answers more quickly)*, from a short
   probe the first time ([the estimate](ask-builtin.md#the-estimate-for-this-processor)).
   **Download Qwen3 1.7B (1.0 GB, huggingface.co) and use it** downloads it (*Downloading: 31 %*, an error in red
   naming huggingface.co, or your model mirror's host, when it fails), makes it Ask's and asks the test question; once it is
   there the button reads **Use and ask a test question**. In the terminal app the built-in
   models are the first numbers of the list, each with its estimate below it, and the last is
   *Skip Ask for now*; each of the server's models says where it runs, *qwen3:8b (On Ollama at
   localhost:11434 · on the graphics card (…))*. Something is always chosen: Ask's model as set
   (unless it is slow here), else the server's suggestion, else the recommended one; **Skip Ask for now** (a button under
   the lists in the desktop app) turns Ask off instead. Then, with a server, its chat models: only models
   that can answer are listed. Embedding models such as
   `bge-m3` are never offered. The suggestion follows the table above; **Download** fetches it.
   **Use and ask a test question** saves it and asks it about a made-up file: *It answered: the
   first word came after 2.4 s.* The first answer takes longest while the model loads.
5. **Speed.** With the built-in chat model: *The built-in chat model runs on the GPU (Metal) when
   it can* (a Mac) or *… on the CPU*. With a server: after the test question, Coxswain asks the server where the model runs. *The server
   runs the model on the graphics card*, or what to do when it runs on the processor (next section).
6. **Keep reading in the background.** *Start with my session* (below).
7. **What is set.** One line each for search inside files, search by meaning (the model and
   server), Ask and *Start with my session*. **Done** closes the guide; the search helper starts
   again with the new settings.

Nothing is downloaded until you press a download button or answer **y**.

## Servers one by one

### Ollama

[ollama.com](https://ollama.com). It listens on `http://localhost:11434`. The guide reads its
list (`/api/tags`) and each model's capabilities (`/api/show`: `embedding`, `completion`), and
downloads with `/api/pull`.

- Recommended models: `bge-m3` for vectors (568 M parameters, 100+ languages), `qwen3:8b` for Ask
  (`qwen3:4b` with less memory, `qwen3:14b` with 16 GB or more). By hand: `ollama pull bge-m3`.
- FreeBSD: `pkg install ollama`, then `ollama serve`. The package runs models on the graphics
  card with Vulkan.
- NVIDIA: Ollama uses CUDA when its CUDA build is installed. On Arch Linux that is
  `sudo pacman -S ollama-cuda` (AMD: `ollama-rocm`, Intel: `ollama-vulkan`), then `systemctl restart ollama`. Other
  systems: [Ollama's GPU guide](https://docs.ollama.com/gpu).
- Check: `ollama ps` shows *100% GPU* in the PROCESSOR column while a model is loaded.

### Lemonade

[lemonade-server.ai](https://lemonade-server.ai), for AMD Ryzen AI and Radeon. It listens on
`http://localhost:13305/api/v1` (older versions on port 8000); the guide tries both. Its model
list labels each model (`embeddings`, `reranking`, the rest chat), and `/system-info` tells
which NPU and Radeon it can use; the guide reads both. Downloads go through `/api/v1/pull`.

- Recommended: an embedding model from its list (`nomic-embed-text-v1-GGUF`) and `Qwen3-8B-GGUF`
  for Ask. On a Ryzen AI machine, the Hybrid (NPU + GPU) and NPU models in Lemonade's model
  manager use the NPU.
- When `/api/v1/health` shows a model on `cpu` while there is a GPU or NPU, the guide says so:
  choose a Hybrid or NPU model, or a GGUF model with the Vulkan or ROCm backend.

### LM Studio

[lmstudio.ai](https://lmstudio.ai). Turn on its server (*Developer* → *Start server*); it
listens on `http://localhost:1234/v1`. Its own API (`/api/v0/models`) says whether a model is
`llm`, `vlm` or `embeddings`, and the guide lists them by that.

- LM Studio downloads models in its own window. When a suggested model is missing, the guide
  says: *LM Studio downloads models in its own window: find bge-m3 there, download it, then look
  again here.* Search for `text-embedding-bge-m3` or `nomic-embed-text` under *Discover*.
- Speed: LM Studio does not say where a model runs. Set *GPU offload* to the maximum in the
  model's settings.

### llama.cpp, Jan, LocalAI, vLLM and others

llama.cpp's `llama-server` listens on `http://localhost:8080/v1` (LocalAI uses the same port;
the guide tells them apart by llama.cpp's `/props`), Jan on `http://localhost:1337/v1`. These do
not say what a model can do, so the guide sends each model one word both ways: to
`/embeddings` (does it make vectors?) and to `/chat/completions` (does it answer?). Start
`llama-server` with `--embedding` for a model that makes vectors. vLLM and other servers on
other ports: type the address under *A server on another machine*.

## Is it using the graphics card?

A model on the processor answers ten or more times slower. The guide checks after the test
question:

| Server | How the guide knows | How you check by hand |
|---|---|---|
| Ollama | `/api/ps`: `size_vram` is 0 for a model on the processor | `ollama ps`: *100% GPU* |
| Lemonade | `/api/v1/health`: the loaded model's `device` | Lemonade's status page |
| LM Studio | It does not say; the guide reminds you of *GPU offload* | The model's settings in LM Studio |
| NVIDIA in general | | `nvidia-smi` shows the server's process and its memory |

The graphics card is found with `nvidia-smi` (NVIDIA, on any system), `pciconf -l` (AMD and
Intel on FreeBSD), the kernel's `/sys/class/drm` and `/dev/accel` (AMD and Intel on Linux),
Lemonade's `/system-info` (AMD on any system), DXGI's list of adapters (AMD and Intel on Windows,
where Lemonade does not say) and the processor (Apple silicon: the machine line names its GPU
after the chip, such as *Apple M3 Pro GPU*).

The graphics in an Intel processor (at PCI address 00:02.0, driven by `i915` or `xe` on Linux,
pci0:0:2:0 on FreeBSD) are counted as a GPU that shares the memory, and the machine line names
them with what they may borrow, such as *Intel Graphics (21 GB)*. They are advised only when they are of the Arc or Xe class (told by the PCI device id on Linux
and FreeBSD, where the machine line then reads *Intel Xe Graphics*, and by the name on Windows) and
may borrow 4 GB or more; older ones (HD, UHD of Haswell to Ice Lake) keep the built-in model and no
server is advised. They are advised for the chat
and vector models only, because that is what was measured: on a Core Ultra (Arc graphics, Mesa
Vulkan) Ollama's Vulkan ran `qwen3:8b` at 10 tokens a second and read a prompt at 340 a second,
against about 4 and 6 for the built-in 4B model on the processor. So the guide recommends Ollama
with `bge-m3` and a chat model of at most `qwen3:8b`, and the *A local Ollama would be faster*
line adds that Ollama leaves such graphics unused unless `OLLAMA_IGPU_ENABLE=1` is set for it. The
code models and the *fits* line of a downloaded file do not count them as a GPU: their speed was
not measured. An Intel card of its own beside them is the one counted.

Some GPUs have (next to) no memory of their own and borrow the processor's: the Radeon in a
Ryzen (a 780M, an 890M, a Steam Deck, a Ryzen AI Max), NVIDIA's Jetson and GB10, Apple silicon.
For them the memory counted is what they may borrow, not the small part the firmware sets
aside: the kernel's GTT size for a Ryzen on Linux (on any kernel; a card is told by files amdgpu
makes only for cards, or by more than 8 GB of memory of its own, unless the kernel names its PCI
device: then the device id tells. The id of a Ryzen's Radeon (a Ryzen AI Max, Strix Point,
Krackan Point, Phoenix, Hawk Point, Rembrandt, Van Gogh, Mendocino, Raphael, Granite Ridge,
Cezanne, Barcelo, Lucienne, Renoir, Picasso or Raven Ridge) counts its carve-out or its GTT size,
whichever is larger, with any carve-out and on any kernel; any other named device is a card and
counts its own memory, so a card of 8 GB or less before Linux 6.7 is not taken for a Ryzen's),
Lemonade's figure for its integrated GPU wherever Lemonade runs, on Windows without Lemonade
what DXGI says the GPU may share (`SharedSystemMemory`, about half the memory) or its carve-out,
whichever is larger, and two thirds of the machine's memory for NVIDIA's (whose `nvidia-smi`
reports no memory of its own), for a Mac and for the graphics in an Intel processor. On Windows a
GPU that Direct3D 12 calls a unified-memory adapter (asked only of an AMD or Intel one with 2 GB of its own
or less), or a Radeon whose device id is one of the
Ryzens above, counts as one that shares the memory (an adapter Direct3D 12 does not run on counts
as one when it has 2 GB of its own or less). On FreeBSD a Ryzen's Radeon (the same device ids, so Renoir, Cezanne and the rest too)
counts two thirds of the memory. A graphics card of its own counts only its own memory, and a card
beside a Ryzen's Radeon (or an Intel processor's graphics) is the one counted. On FreeBSD an AMD
card's memory is not read. With several NVIDIA cards their memory is added up, since Ollama
spreads a model over them, and the machine line shows the count when they are the same model,
such as *NVIDIA GeForce RTX 3060 ×2 (24 GB)*.

## Keep reading in the background

Coxswain reads your files and makes their vectors only while an app runs, and for ten minutes
after. With **Start with my session**, the [search helper](helper.md) starts when you log in,
so the store follows your files between launches and the first pass is done while no window is
open. It uses a little processor time when files change and pauses on battery
([Battery](battery.md)). The same step asks when what has piled up is read: *Only when the machine is idle*
(chosen for you), *Gently, all the time* or *Full speed*
([Reading when the machine is idle](idle-reading.md)). No administrator rights are needed.

| System | What is registered | Check that it runs | Turn it off |
|---|---|---|---|
| FreeBSD | An XDG autostart entry, `~/.config/autostart/coxswain-index.desktop` ([other ways](../systems/freebsd.md#the-search-helper)) | `pgrep -lf index-helper` | Untick it, or `coxswain --index-service off` |
| NetBSD, OpenBSD, illumos | The same entry; rc.d, `rcctl` or SMF are the other ways ([NetBSD](../systems/netbsd.md#the-search-helper), [OpenBSD](../systems/openbsd.md#the-search-helper), [illumos](../systems/illumos.md#the-search-helper)) | `pgrep -lf index-helper` | Untick it, or `coxswain --index-service off` |
| Linux | A systemd user service, `coxswain-index.service` | `systemctl --user status coxswain-index` | Untick it, or `coxswain --index-service off` |
| macOS | A LaunchAgent, `~/Library/LaunchAgents/dk.mwo.coxswain.index.plist` | `launchctl list \| grep coxswain` | The same |
| Windows | A *Run* entry for your user in the registry | Task Manager → *Startup apps* lists Coxswain | The same, or disable it in Task Manager |

Desktop app: the guide's step 6, or *Settings → Finding files → Details → Background
reading → Start with my session*. Terminal app: the guide, or `coxswain --index-service on|off`.

## Where your data goes

Nothing leaves the machine unless you choose a server elsewhere. The guide only asks the
servers on `localhost` what they have. A server on another machine gets your search words and
the text of your files (for vectors), and your questions and the passages they are answered
from (for Ask). Settings and the guide say so in bold, with the server's address. See
[Privacy](../reference/privacy.md).

## Settings and config.toml

The guide writes the same keys as Settings:

| Step | `config.toml` |
|---|---|
| 1 | `[search] text = true` |
| 2–3 | `meaning = true`, `meaning_engine = "builtin" \| "ollama" \| "openai"`, `meaning_url`, `meaning_model` |
| 4 | `ask_model` |
| 6 | (the system's registration, not a key) |

```toml
[search]
text = true
meaning = true
meaning_engine = "openai"
meaning_url = "http://localhost:13305/api/v1"
meaning_model = "nomic-embed-text-v1-GGUF"
ask_model = "Qwen3-8B-GGUF"
```

**Desktop app and terminal app:** the steps, the checks and the advice are the same (the logic
lives in `coxswain-core`). The desktop app shows all steps on one page; the terminal app asks
them in order on the command line.

## Questions

#### I have no Ollama or any server. Does search by meaning work?

Yes. The built-in model needs nothing installed: it runs inside Coxswain's search helper, on the
GPU through Metal on a Mac with Apple silicon and on the processor elsewhere. In step 2 leave
*The built-in model* chosen (it is marked **recommended** when no server answers) and press
**Download the built-in model** in step 3. Ask works without one too: the
[built-in chat model](ask-builtin.md) in step 4.

#### I pressed the download button and nothing seemed to happen. Why?

Before 2.1.1 the guide did not show the download's end, and hid its error, when the built-in
model was chosen: meaning was turned on, but the page went on showing *off*. Now the percentage
shows while it downloads, *Search by meaning is on, with the built-in model…* when it is done,
and the error in red when it fails. The download comes from huggingface.co: a network that
blocks it fails with that address in the error, and the error says a [model mirror](models.md#where-models-come-from) can be set.

#### Why does the address field show `http://192.168.1.20:11434`?

It is a grey example, not a value: the field is empty until you type. Nothing is filled in from
your machine or your network.

#### The guide finds no server, but Ollama is running. Why?

The guide asks `localhost` on the usual ports and waits less than a second for each. An Ollama
started with `OLLAMA_HOST` on another port, or in a container without the port published, is
not found: type its address under *A server on another machine*, e.g. `http://localhost:11500`.

#### Why does it not offer my model for Ask?

Only models that can answer are listed. On Ollama a model whose capabilities lack `completion`
(an embedding model such as `bge-m3`) is left out. On llama.cpp, Jan and LocalAI, a model that
did not answer the one-word test is left out. Load it in the server, then press **Look again**. An Ollama cloud model (`gpt-oss:120b-cloud`, `gemma4:cloud`, or one made from one) is left out
too: Ollama sends every question to it on to `ollama.com`. To use one anyway, type its name in
*Chat model* in Settings; the option then shows *can leave this machine (ollama.com)*.

#### Which is better, the built-in model or a server?

On a processor alone, the built-in model: it needs nothing installed. With a graphics card or an
NPU, a server: `bge-m3` finds more and is many times quicker. The [search quality
numbers](../reference/performance.md#search-quality) compare them.

#### It says the model runs on the processor. What do I do?

Do what the line says for your server: on Arch Linux `sudo pacman -S ollama-cuda` (or
`ollama-rocm`) and `systemctl restart ollama`; elsewhere [Ollama's GPU
guide](https://docs.ollama.com/gpu); in Lemonade a Hybrid or NPU model; in LM Studio *GPU
offload*. Then run the guide again and ask the test question.

#### Why does it say Ollama would be faster?

The machine has a graphics card, and no model server answers, so the built-in models run on the
processor: they use only a Mac's GPU. Ollama on that card makes the vectors and answers many
times quicker. The line names the backend (CUDA, ROCm, Vulkan) and the command or page for your
system ([A graphics card and no server](#a-graphics-card-and-no-server)); Coxswain installs
nothing. The built-in models work all the same. The tip is also shown under Ask in Find and on
the model's line in Settings, until you install Ollama or silence it: *Don't show again* in
Settings (terminal app: **Delete**), **×** or **Delete** in Find, **Dismiss** on the notice.
*Show again* in Settings brings it back. The guide keeps saying it in step 2 while it holds ([Servers](servers.md#why-does-it-say-a-server-would-be-faster-and-how-do-i-stop-it)).

#### Why does it suggest Ollama for the graphics in my Intel processor, and why is it not working?

They read the same memory as the processor, but measured on a Core Ultra, Ollama's Vulkan on them
beat the built-in models on the processor by a wide margin (`qwen3:8b`: 10 tokens a second written,
340 read, against about 4 and 6 for the built-in 4B model), so the guide suggests it, with a chat
model of at most `qwen3:8b`. Older ones (HD, UHD before Tiger Lake) are not advised: they keep the built-in model. Ollama ignores the graphics in a processor unless it is started with
`OLLAMA_IGPU_ENABLE=1` (a systemd service: `systemctl edit ollama`, then
`Environment="OLLAMA_IGPU_ENABLE=1"`), and on Arch it needs the `ollama-vulkan` package. If Ollama
runs but on the processor, the speed step says so with the same hint. Larger models and the code
models are not advised there: their speed was not measured.

#### Does changing the model start over?

Only a real change of the vectors' model does. You are told first how many files are read again
and about how long. `bge-m3` and `bge-m3:latest` are the same model. See
[Servers](servers.md#why-does-switching-the-model-start-over).

#### Can I run the guide again later?

Yes, as often as you like. It shows what is set now, and a step you skip keeps its setting.

#### My Lemonade is on port 8000. Is that a problem?

No. The guide tries 13305 and 8000. Settings takes whatever address you give it.

---
[← Previous: Search](README.md) · [Next: Find →](find-file.md)
