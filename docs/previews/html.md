[← README](../../README.md) · [Docs index](../README.md) · [The preview pane](README.md)

# HTML pages, sandboxed

An `.html`, `.htm` or `.xhtml` file is shown as a browser shows it, with its own styles,
pictures and fonts, but inside a sandbox: no script runs and nothing is fetched from the web.
A page you downloaded cannot run code or tell anyone that you opened it. The terminal app shows
the page's text, with its headings, lists, tables and links. When you want a page's own scripts
(a report's search box), **Alt+Q** runs them in a sealed window of their own, with no network:
[Run a page's own scripts](html-scripts.md).

![The desktop app with index.html from ~/projects/website under the cursor: the preview shows the page with its own stylesheet (the green heading Rocket), Rendered and Source at the top right](../screenshots/previews-html.png)

## How to use it

1. Put the cursor on the HTML file and press **Space** or **F3**.
2. **Rendered** (the default) shows the page; **Source** shows the HTML, highlighted.
3. **Alt+Q**, or the *Run this page's scripts* button above the page, runs its own scripts in a
   sealed window with no network ([Run a page's own scripts](html-scripts.md); FreeBSD, the
   other BSDs and Linux).
4. **Enter** opens the page in your browser, where its scripts run with the network.

| Key | Desktop app | Terminal app |
|---|---|---|
| **Space** / **F3** | Shows or hides the pane | **F3** shows the page's text; **Tab** to its *Source* tab |
| **Alt+Q** | Runs the page's own scripts in a sealed window ([more](html-scripts.md)) | Says it is in the desktop app only |
| **Enter** | Opens the page in your browser | The same |

## What is allowed, and what is blocked

The page is drawn by the documents' viewer in the sealed web view, the same frame the other
documents use ([Documents](documents.md)). The viewer reads the page, removes its scripts and
draws the rest as the page's own document, its `<html>` and `<body>` with their attributes (a
theme set by `data-theme` on `<html>`, rules for `body > …` and a body one screen high whose
inner box scrolls all work as in a browser), in its own frame, which has no origin, no network
and none of the app's calls. Pictures, style sheets, video and sound the page names beside it are asked of the app one
at a time, which serves them only from the page's folder and below.

| | In the preview |
|---|---|
| The page's HTML and inline `<style>`, the attributes of its `<html>` and `<body>` (old colours such as `<body text=… link=…>` too) | Shown |
| Stylesheets, pictures, fonts, video and audio in the page's folder or below (`style.css`, `img/logo.png`) | Loaded; relative paths resolve from the page's folder (a style sheet's own `url(…)` from its folder). At most 1,024 files, eleven folders down; hidden files and folders (`.git/…`) never |
| Files elsewhere on the disk (`../shared/style.css`, `/home/me/photo.jpg`) | Blocked: only the page's own folder is served |
| `@import` inside a style sheet | Followed, four deep and 64 at most in all, from the page's folder or below |
| Links | A web address (`https://`, `mailto:`) shows its whole address and asks *Open this address in your browser?* first; a link inside the page (`#part`) scrolls to it; others go nowhere. **Enter** opens the page in your browser |
| Pictures and fonts written into the page as `data:` URLs | Shown |
| `<script>`, `onclick=` and other scripts | Not in the preview (the frame runs none of the page's); **Alt+Q** runs them in a sealed window of their own ([Run a page's own scripts](html-scripts.md)) |
| Anything from the web: `https://` pictures, stylesheets, web fonts, trackers | Blocked (`default-src 'none'`) |
| Frames inside the page, forms, pop-ups, plug-ins | Blocked |
| Access to the app or to other pages | None: no script of the page runs, and the frame has no origin |
| A character set the page names (`<meta charset="iso-8859-1">`) | Read so |

The frame has a white background whatever the theme, as a web page expects.

## What you see

- The page, scrollable, filling the pane.
- Pictures from the web show as empty boxes or their alt text; web fonts fall back to local
  ones.
- A page that builds itself with JavaScript (many web apps) shows only what its HTML holds,
  often an empty page or a *"please enable JavaScript"* note, until you press **Alt+Q**.
- Above the page, the **Run this page's scripts** button with its key (not on macOS and
  Windows).

## Settings and config.toml

None. The preview's sandbox cannot be switched off: **Alt+Q** runs a page's own scripts in a
sealed window ([Run a page's own scripts](html-scripts.md)), and **Enter** opens it in your
browser.

## In the terminal app

**F3** shows the page as text: headings bold, lists with bullets, tables as rows of cells,
code in its own colour and links underlined; **Enter** on a link (or a click) shows its address
and asks before it opens in your browser. Scripts, styles and pictures are left out. **Tab**
moves to the *Source* tab, the HTML highlighted. **Enter** on the file in the panel opens the
page in your browser.

## Questions

#### Why does the page look broken or empty?

Its content comes from JavaScript, or its styles come from the web. Neither reaches the preview,
on purpose. Press **Alt+Q** to run the page's own scripts in a sealed window with no network
([Run a page's own scripts](html-scripts.md)), **Enter** to open it in your browser, or
**Source** to read the HTML.

#### Why are HTML files not just shown as code, as before?

They were, until Coxswain 1.17.0. With scripts and the network cut off,
a page can be shown safely, and seeing it is what you usually want. **Source** gives the old
view, and the choice sticks.

#### Can a downloaded page find out that I looked at it?

No. Tracking pixels, web fonts and scripts are how a page reports back, and all three are
blocked: nothing leaves your machine when the preview shows a page.

#### Are pictures next to the page shown?

Yes. Pictures, stylesheets and fonts in the page's folder or below it (`img/logo.png`,
`assets/site.css`, the fonts a stylesheet names) load from disk, as in a browser opening the
file. Files above its folder (`../shared/site.css`) do not.

#### Can I click links in the preview?

A web address, yes: the preview shows the whole address and asks *Open this address in your
browser?*, and opens it only with **Open**. A link to another file next to the page does
nothing; open the page with **Enter** to follow those in your browser.

#### Why is the page white in a dark theme?

A web page sets its own colours and expects a white page under them; the frame gives it one, as
a browser does.

#### Is a very large HTML file cut off?

Not up to 4 MB: the viewer reads the whole page, as a browser does, and it fills the pane and
scrolls to its end. A report that brings its own search box shows the box, but typing in it
does nothing, since no script runs; open it with **Enter** and search there. **Source**
shows the first 512 KB of its text (*Showing the first 512 KB*). A larger page is shown as its
source, highlighted, as a text file is: drawing it would take the desktop app's own thread for
seconds. The terminal app draws up to 16 MB of it.

---
[← Previous: Documents](documents.md) · [Next: Run a page's own scripts →](html-scripts.md)
