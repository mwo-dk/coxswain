[← README](../../README.md) · [Docs index](../README.md) · [The preview pane](README.md)

# Run a page's own scripts, sealed

The preview shows an HTML page without its scripts ([HTML pages, sandboxed](html.md)), so a page
that builds itself or searches itself by JavaScript (a test report, a coverage report, a page
exported from a notebook) shows only part of what it can do. **Run this page's scripts** runs
that page's own scripts when you ask, for that one file, in a window of its own that has no
network and reaches no other file. Leaving the file stops them.

- [How to use it](#how-to-use-it)
- [What the page can do, and what it cannot](#what-the-page-can-do-and-what-it-cannot)
- [Why a window of its own](#why-a-window-of-its-own)
- [Systems](#systems)
- [In the terminal app](#in-the-terminal-app)
- [Settings and config.toml](#settings-and-configtoml)
- [Questions](#questions)

![The desktop app with test-report.html under the cursor: the preview shows the page without its scripts and the Run this page's scripts button with Alt+Q above it; the page's own window, titled test-report.html: scripts on, no network, has fuel typed in its search box and shows 2 of 7 tests](../screenshots/previews-html-scripts.png)

## How to use it

1. Put the cursor on an `.html`, `.htm` or `.xhtml` file. The preview pane (**Space**) shows the
   page without its scripts, with a **Run this page's scripts** button above it that names its
   key, **Alt+Q**.
2. Press **Alt+Q**, click the button, or pick *Run this page's scripts* in the action menu
   (**Shift+F10**) or the command list (**F9**). The page opens in a window of its own, titled
   *report.html: scripts on, no network*, with its scripts running; the status line says
   *report.html: its scripts run in a window of their own, with no network. Leaving the file
   closes it; Alt+Q again stops them.*
3. Use the page there: its search box, its sorting, its tabs.
4. Move the cursor to another file, or change folder or tab: the window closes and the scripts
   stop. **Alt+Q** again on the page, or closing the window, stops them too; the status line
   then says *report.html: its scripts are stopped.* Closing the app's own window closes the page's too.
   Holding **Alt+Q** down starts them once.

| Key | Desktop app | Terminal app |
|---|---|---|
| **Alt+Q** | Runs the page's scripts in their window; again, stops them | Says that this is in the desktop app only, and why |
| **Shift+F10**, **F9** | *Run this page's scripts* is listed on an HTML file | Listed too, with the same answer |

A hint on an HTML file names the key the first few times.

## What the page can do, and what it cannot

The window is a sealed view, served by the same protocol as the preview's frames, with a
policy of its own:

| | In the window |
|---|---|
| The page's own inline `<script>`, `onclick=` and the like, `eval` | Run |
| Its inline `<style>`, pictures and fonts written into it as `data:` | Shown |
| Video and sound, `data:` ones too | Not played: the media engine could fetch past the policy |
| `alert()`, `confirm()`, `prompt()`, `print()` | Do nothing: no dialog opens |
| Anything from the web: `fetch`, `XMLHttpRequest`, WebSocket, `EventSource`, `sendBeacon`, pictures, style sheets, fonts, `preconnect`, WebRTC | Blocked: the policy allows no address at all (`connect-src 'none'`), WebRTC is off, and the window's network goes to a proxy inside the app that answers nothing |
| Other files: pictures, scripts and style sheets beside the page, the rest of the disk | None: the window is served the page and nothing else |
| Links, forms, a refresh, `location = …`, pop-ups, downloads | Go nowhere: the window stays on its page; a link inside the page (`#part`) still scrolls |
| Frames, workers, plug-ins | Blocked |
| Storage, cookies | None: the page has no origin, so `localStorage` and cookies are refused and nothing is kept |
| The app, its calls and other pages | Out of reach: the window gets no key to the app's calls, the app answers only its own page, and every other view has an address of its own |
| Camera, microphone, screen, clipboard | Off, set before the page is loaded |

So a page that needs files beside it (`script.js`, `style.css`, a folder of pictures) runs
without them. A self-contained page, with everything inside one file, runs whole.

## Why a window of its own

A script that loops for ever stops the web view it runs in. Run in the preview pane, it would
stop the whole app, because the pane is part of the app's own web view. Its own window has a web
process of its own: only that window stops, and leaving the file, **Alt+Q** or closing the
window ends that process at once.

## Systems

| System | What you get |
|---|---|
| FreeBSD, OpenBSD, NetBSD, Linux | The button, the key and the window, as above (WebKitGTK) |
| macOS and Windows | The page without its scripts, as in the preview: no button, and *Run this page's scripts* is not offered. Their web views (WKWebView, WebView2) let a page's WebRTC, and on macOS a `preconnect`, out past any policy, so Coxswain runs no page's scripts there. **Enter** opens the page in your browser |

## In the terminal app

A terminal has no web engine, so the terminal app runs no page's scripts. **Alt+Q** or the menu
entry says so on the status line: *A page's scripts run only in the desktop app: a terminal has
no web engine to run them in*. The page is shown as text ([HTML pages](html.md#in-the-terminal-app)).

## Settings and config.toml

The key is the action `page_scripts` in `[keys]` (default **Alt+Q**); see
[Keys](../customise/keys.md). There is no setting to run scripts without the press: every page,
every time, waits for it.

## Questions

#### Can the page send anything out, or read my files?

No. It has no network at all: no fetch, WebSocket, form, link or navigation out, and its window's
network goes to a proxy that answers nothing. It is served its own file and nothing else, not
even the pictures beside it, and it cannot reach the app or other pages.

#### Why does the page run in a window of its own and not in the preview pane?

A script that loops for ever would freeze the whole app in the pane. In a window of its own only
that window stops; leaving the file, **Alt+Q** or closing the window ends it.

#### Why is it not offered on macOS or Windows?

Their web views let a page's WebRTC, and on macOS a `preconnect`, out past any policy, so
Coxswain runs no page's scripts there. The preview shows the page without them, and **Enter**
opens it in your browser.

#### Why is the page's script missing a picture, a style or another script?

The window is served the page alone. A page that loads `app.js` or `style.css` from beside it
runs without them; a page with everything inside it runs whole. **Enter** opens it in your
browser, with its files.

#### Do the scripts keep running when I look at another file?

No. Moving the cursor off the page, changing folder or changing tab closes the window. Each run
starts afresh: the page keeps nothing between runs.

#### Can I let a folder's pages run their scripts without the press?

No. Every page waits for **Alt+Q** or the button, every time.

---
[← Previous: HTML pages, sandboxed](html.md) · [Next: PowerPoint and Office →](office.md)
