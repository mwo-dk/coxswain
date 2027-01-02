[← README](../../README.md) · [Docs index](../README.md) · [Panels and keys](README.md)

# The full guide, built in (English)

Every page of these docs, and the README, is built into both apps: the guide of the very
version you run, read offline. Open it from Help, from the command list, or with **Read more**
on a feature in [Features and questions](features.md), which opens that feature's page. Type to
search it. The guide is in English, and says so; the features, their questions and answers in
F1 are in your language.

![The desktop app's Full guide (English), "This guide is in English." beside the title, Back, Contents and Close at the right: the search field and the contents at the left, the Find page at the right with its first picture shown as a link, Picture: … (opens on GitHub)](../screenshots/panels-full-guide.png)
![The terminal app's Full guide (English) with "bin" typed: the lines of the guide that hold it, each after its page's title, the first one lit, and the key line Type to search the guide · ↑↓ PgUp PgDn choose · Enter read · Esc close](../screenshots/panels-full-guide-tui.png)

- [How to open it](#how-to-open-it)
- [What you see](#what-you-see)
- [Searching the guide](#searching-the-guide)
- [Links and pictures](#links-and-pictures)
- [Translate this page](#translate-this-page)
- [Settings and config.toml](#settings-and-configtoml)
- [In the terminal app](#in-the-terminal-app)
- [Questions](#questions)

## How to open it

| Where | Desktop app | Terminal app |
|---|---|---|
| Help | **F1**, then the *Full guide (English)* button at the top | **F1**, then **D** (Help's last line says so) |
| A feature | **F1** → *Features and questions*, **Read more** on the feature: its page | **F1**, **Tab**, the feature under the cursor, **Enter**: its page |
| The command list | **F9**, *Full guide (English)* | The same |

**Esc** goes back to where you opened it: Help, or Features at the feature you were on.

## What you see

| | Desktop app | Terminal app |
|---|---|---|
| Layout | A window with the contents (or the search's hits) at the left and the page at the right; *This guide is in English.* beside the title | A list of the pages (or the search's hits) with a search line at the top; **Enter** shows a page in the [viewer](../commands/view-and-edit.md), wrapped, its Markdown coloured |
| The page | Drawn as the [Markdown preview](../previews/text-and-code.md) draws it: headings, tables, code, the diagrams | The Markdown as text, from the line you picked; the viewer's title is *<page> — full guide (English)* |
| Moving | Click a page in the contents, a link on the page, **Back** (**Alt+Left**) and **Contents**; **Up**, **Down**, **PageUp**, **PageDown** scroll | **Up**, **Down**, **PageUp**, **PageDown** in the list; in the viewer its keys (**/** or **F7** to search the page, **w** wrap); **Esc** back to the list |

The pages come in the order of the [docs index](../README.md): the index, each area's index
and its pages, then the README.

## Searching the guide

Type in the search field (the terminal app: type in the list). The lines of the guide that hold
every word you typed are listed in reading order, each with its page's title, at most 200; case
and diacritics do not matter. Pick one: the desktop app opens its page at the heading the line
is under, the terminal app at that line. Nothing matches: *No line of the guide holds these
words.* **Esc** in the desktop app clears the search first, then closes; **Backspace** takes a
letter back in both.

## Links and pictures

A link to another page of the guide opens it in the guide. Any other link, to a file of the
repository that is not a docs page or to another site, opens your browser, and only when you
click it; the status line says *Opening https://…*. Nothing else in the guide reaches the
network ([Privacy](../reference/privacy.md)).

The pictures are not built in (they are some 60 MB): each shows as *Picture: …* with its
description, a link that opens it on GitHub. Built in, the guide adds about 1 MB to each app:
its Markdown, compressed.

A copy of the terminal app built from crates.io (`cargo install --locked coxswain`, and so a pkgsrc
package that builds from the crates.io files) has no `docs/` to
build the guide from: there **Read more** and *Full guide* open the page on GitHub in your
browser instead, and say so.

## Translate this page

When the app speaks another language than English and [Ask](../search/ask.md) has a chat model,
a page can be translated into your language by that model: the built-in chat model or the
model on your server. Nothing else is used, and nothing is downloaded for it.

| | Desktop app | Terminal app |
|---|---|---|
| Start | *Translate into <language>* at the top of the guide | **t** in the viewer of a page (the key line names it), or *Translate into <language>* in its action menu (**Shift+F10**) |
| While it comes | Section by section from the top, the English turns into your language as it is written, under *Translating with <model>… Esc stops*; what is still to come stays in English, so the whole page can be read | The same; the line under the text says *Translating with <model>… Esc stops* |
| Marked | *Machine translation by <model>: it may be wrong. The English page is the guide.* above the page | The viewer's title ends *— machine translation by <model>* |
| English again | *Show the English page* | **t** again, or *Show the English page* in its action menu |

A page goes to the model a section (a heading and what is under it) at a time, a long one in
pieces of a few paragraphs; code blocks, and the lines of links
to the pages around, are kept as they are and not sent. A whole translation is kept in Coxswain's cache, under `previews/guide-sections/<language>/`, named
by the English page's text and the model: the next time it shows at once, and a page that changed in a newer
version is translated anew. Clear it with the previews in [Disk use](../reference/disk-use.md).
A translation stopped half-way, or one the model cut short or left empty, is not kept: the page
shows in English again with *The translation came back cut short or empty, so it was not kept.*
Only a heading with nothing under it that the model left out does not stop it: that one stays in
English.
Each section of a translated page keeps the English one's anchor, so a search hit and a link to a
part of the page land there, while the translation comes and after it, also when the model left a
heading out or made two of one. The section you are reading stays on the screen while those above
it change, and when you go back to English.

**Nothing leaves the machine** with the built-in chat model or a model on a server on this
machine (`localhost`, `127.0.0.1`, `::1`). With a server elsewhere, or an Ollama cloud model
(`:cloud`, `-cloud`, or one made from one) on Ollama here, which sends it on to `ollama.com`,
the page goes there, so the button's tip names the server and the app asks first. It also asks
while Ollama has not said what its models are (it did not answer within half a second), or does
not list this model yet: any model under a plain name may be made from a cloud model, so the
host is then *perhaps ollama.com*. The question: *This page
goes to <host> to be translated, the only thing that leaves this machine. Send it?* (desktop
app: **Send** or **Cancel**; terminal app: press **t** again to send it). It asks again for every
page, and when the server is another one by the time you say yes; a page translated before shows at once, without asking, since nothing is sent for it.
Settings → *Privacy and updates* lists it under what can leave, with the server: *Pages of the
full guide you translate, after you say yes to each*.

With Ask off, or the built-in chat model not downloaded, there is no *Translate* and the guide
says once why: *Translate this page needs Ask with a model: the built-in chat model, or a
server, in Settings → Ask.* In English there is nothing to translate into, so no button.

The button names your language as a sentence in it does: *Oversæt til dansk*, *Přeložit do
češtiny*, *Auf Deutsch übersetzen*, not the name it has in the list of languages.

## Settings and config.toml

| Action | Config name | Default key |
|---|---|---|
| Full guide (English) | `full_guide` | none (from Help or **F9**) |

Give it a key of its own under `[keys]`, e.g. `full_guide = ["Ctrl+F1"]` ([Changing keys](../customise/keys.md)).

## In the terminal app

The same guide, as a list of pages and the viewer. Links are not followed in the viewer: go
back to the list with **Esc**, or search for the page's name. **D** in Help opens it.

## Questions

#### Can I read the guide in my language?

With Ask set up, yes: *Translate into <language>* (terminal app: **t** or **Shift+F10** on a page) has your own
model translate the page, marked as a machine translation, the English one a click away. Without
it the guide is in English; the features and their questions in F1 are in your language.

#### Why is part of the page still in English while it is translated?

The model writes one section at a time, from the top, and the rest stays in English until its
turn, so you can read on or follow a link at once. Stopped or failed, the whole page is in
English again.

#### Does the guide need the internet?

No. It is built into the app, the guide of this very version. Only a link to another site, or
a picture, opens your browser, and only when you click it.

#### Why is it in English?

The guide is long and changes every week, so it is written in English only. The features in
[Features and questions](features.md), their questions and answers are in your language. With
Ask set up, [Translate this page](#translate-this-page) has your own model translate a page.

#### How do I search it?

Type in its search field (in the terminal app, just type): the lines that hold every word are
listed. Pick one to read its page there.

#### Why are there no pictures?

They would add some 60 MB to each app. Each picture is a link that opens it on GitHub, when you
click it.

#### Is it the guide of my version?

Yes. It is built from the same commit as the app, so its keys and screens are the ones you
have. The guide on GitHub is that of the newest version.

---
[← Previous: Features and questions](features.md) · [Next: What can I do with this? →](action-menu.md)
