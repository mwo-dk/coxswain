[← README](../../README.md) · [Docs index](../README.md)

# Commands, the user menu and scripts

Under the panels is a command line, as in Norton Commander: whatever you type that is not a key
goes there (in the desktop app after **Ctrl+K**, since typing letters jumps to names there), and **Enter** runs it in the active panel's folder. **F2** runs commands you keep in
`config.toml` and, in the desktop app, scripts you keep in a folder. **F3** and **F4** view and
edit, **Shift+F4** edits in Coxswain's own editor, and **Enter** opens a file in its default
application. The two apps differ most here: the terminal app hands the terminal to the program,
the desktop app collects its output.

![The terminal app in the Classic blue theme: two panels, and under them the command line with the prompt /home/demo/projects/rocket> and a cursor, then the F-key bar with 2 Menu, 3 View and 4 Edit](../screenshots/tui-panels.png)
*The terminal app's command line under the panels, with the folder as its prompt.*

| Page | What it covers |
|---|---|
| [The command line and its output](command-line.md) | Typing a command, `cd`, **Ctrl+Enter** to add a name, the shell used, and where the output shows in each app (**Ctrl+O**, the *Command output* pane) |
| [The user menu, F2](user-menu.md) | A terminal here, a file's SHA-256 and `git status` per system, *Add your own command…*, `[[user_menu]]`, `%f` `%d` `%s` `%%`, `wait`, `when`, entries to copy |
| [Scripts](scripts.md) | The `scripts` folder: every program in it is an entry of **F2** in both apps, run with the marked files as arguments |
| [View and edit, F3 and F4](view-and-edit.md) | The viewer and the editor: `viewer`, `editor`, `$PAGER`, `$VISUAL`, `$EDITOR`, and why **F3** is the preview in the desktop app |
| [The built-in editor, Shift+F4](editor.md) | Editing a text file inside Coxswain: keys, find and replace, undo, what saving keeps (encoding, line endings, permissions), a file changed elsewhere |
| [Opening files](opening-files.md) | **Enter** and a double-click: folders, archives, disk and container images, games on their board, programs, and files in their default application; what **F3** does on each |

## Keys at a glance

| Key | Desktop app | Terminal app | Does |
|---|---|---|---|
| Any plain character | Jumps to a name ([Quick search](../panels/quick-search.md)); *Typing letters* can send it to the command line | Goes into the command line; *Typing letters* can make it jump | Starts a command |
| **Ctrl+K** | Opens the command line (focus) | Opens the command line | *Command line* |
| **Enter** | Runs the line (when it has text), else opens | Runs the line (when it has text), else opens | [Command line](command-line.md), [Opening files](opening-files.md) |
| **Esc** | Clears the line | Clears the line | |
| **Ctrl+Enter**, **Ctrl+J** | Adds the name under the cursor to the line | Same | *Path to command line* |
| **Ctrl+O** | One pane or two | Shows the last command's output | *Panels on/off* |
| **F2** | *Scripts* menu: `[[user_menu]]` and script files | *User menu*: `[[user_menu]]` | *Menu* |
| **F3** | Shows or hides the preview pane | Opens the file in the built-in viewer | *View* |
| **F4** | Opens the file in `editor`, else its default application | Opens the file in `editor`, `$VISUAL` or `$EDITOR`, else the built-in editor | *Edit* |
| **Shift+F4** | Opens the file in the [built-in editor](editor.md) | The same, full screen | *Edit here* |

Every key can be changed under `[keys]` ([Changing keys](../customise/keys.md)).

---
[← Previous: Cloud storage](../organise/cloud-storage.md) · [Next: The command line and its output →](command-line.md)
