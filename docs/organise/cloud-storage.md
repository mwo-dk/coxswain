[← README](../../README.md) · [Docs index](../README.md) · [Tags, notes, favourites and the sidebar](README.md)

# Cloud storage

Object stores in the cloud, browsed as folders, read-only: Amazon S3 and the stores that speak
its API (MinIO, Cloudflare R2, Backblaze B2, Wasabi, Hetzner, Scaleway, OVH and others), and
Azure Blob Storage (Azurite too). Each store you name in `config.toml` is a folder, each bucket
(Azure: container) a folder in it, and each `/` in an object's key a folder below that. The
preview shows an object, and **F5** copies objects or whole folders out to a folder on your disk.
Nothing in the store is ever changed.

Unlike [Clouds](clouds.md), which are folders a sync app keeps on your disk, cloud storage is
asked over the network. So nothing happens until you name a store yourself, and Settings names
the server each one asks.

![The desktop app in cloud storage: the path ~ › @storage › minio › rocket with the badge "read-only · F5: copy out"; the bucket's folders backups, photos and reports, then budget-2027.xlsx, notes.txt and README.md with their sizes and dates; README.md under the cursor and rendered in the preview as "Rocket project files"; Cloud storage highlighted in the sidebar with 1 item](../screenshots/gui-cloud-storage.png)

## Contents

- [How to reach it](#how-to-reach-it)
- [Naming a store](#naming-a-store)
- [What you can do there](#what-you-can-do-there)
- [The two apps](#the-two-apps)
- [config.toml](#configtoml)
- [Questions](#questions)

## How to reach it

| Where | Desktop app | Terminal app |
|---|---|---|
| Key | **Shift+F9** (`cloud_storage`) | **Shift+F9** |
| Menu | *Cloud storage* in the sidebar (shown once a store is named); **F9** lists *Cloud storage* | **Alt+F1** / **Alt+F2** list *Cloud storage: n named*; **F9** lists *Cloud storage* |
| Hint | In a store, the status bar says once or twice that **F5** copies out | The same, on the status line |

With no store named, **Shift+F9** says on the status line how to name one. A store that cannot be
opened (its variable not set, say) gets a notice once, naming the store and why.

## Naming a store

Each store is a `[[storage.stores]]` table in `config.toml` (*Settings → Privacy and updates* has
the button that opens it). A secret is never written there: each comes from the environment
variable a `*_env` key names, read when the store is opened.

An S3 store, here a MinIO on this machine:

```toml
[[storage.stores]]
name = "minio"
kind = "s3"
endpoint = "http://localhost:9000"
access_key_id = "minioadmin"
secret_key_env = "MINIO_SECRET"
```

Amazon S3 itself needs no `endpoint`, only the `region`; Cloudflare R2 takes
`endpoint = "https://<account>.r2.cloudflarestorage.com"` and `region = "auto"`.

An Azure storage account, by its connection string:

```toml
[[storage.stores]]
name = "logs"
kind = "azure"
connection_string_env = "LOGS_CONNECTION"
```

The connection string holds the account's key (`AccountKey=`) or a shared access signature
(`SharedAccessSignature=`). `UseDevelopmentStorage=true` is Azurite on `127.0.0.1:10000`.

Start the app from a shell that has the variables set (or set them for your session). A store
whose variable is missing is still listed; opening it says which variable is not set, and so
does a notice. A name that cannot be a folder's (empty, or with a `/`) and a name used twice get
a notice too; only the first of two stores of one name is used.

Use `https://` endpoints. A store on another machine asked over plain `http://` gets a notice:
on the way there, its requests can be read, a shared access signature with them. `http://` on
this machine (`localhost`, `127.0.0.1`, an emulator) is fine.

## What you can do there

| You do | What happens |
|---|---|
| **Enter** on a folder, **Backspace** or `..` | Into it, or back up: the store's buckets, a bucket's folders and objects |
| Cursor on an object (desktop app) | The preview fetches it and shows it, as for a file on disk, when it is at most 16 MB (`preview_mb`); a larger one says so |
| **F3** (both apps), **Enter** on an object (terminal app) | The viewer on a fetched copy, to the same size |
| **F5** | Copies the marked objects and folders (a whole bucket too) to the other panel's folder, as from a disk. Nothing is overwritten: a name that is there already is refused. Stopping it (**Stop** on the progress bar in the desktop app, **Esc** in the terminal app, as for any copy: [Stopping it](../files/copy.md#stopping-it)) removes what it had written |
| **F6**, **F7**, **F8**, **Shift+F6**, **F4** | Refused, the status line says *Cloud storage is read-only here* |

Folders here are not measured and a folder's preview shows no counts, no total size and no
notes: each count or size would be another request. *Compare folders* is refused here for the same reason: copy the folders out first. A
folder lists at most 100,000 entries; past that the status line says *Only the first 100000
entries of this folder are listed: the store holds more*. A tab or panel that was in cloud storage when the app
closed starts at home the next time, so nothing is asked of a store until you open it.

A copy of a folder is whole or nothing: it is refused before anything is written when the folder
holds more than 100,000 objects, when one of its keys cannot be a file's name here (see below; the
message counts them and names the first), or when a file and a folder in it have the same name.
On Windows and macOS, whose disks do not tell `A` from `a`, names in it that differ only in case
are refused too.
An empty object named like a folder (as Azure makes them with a hierarchical namespace) is taken
as that folder. Each file is its owner's only while it is written, then gets the permissions a
new file gets. An object stored compressed (`Content-Encoding: gzip`) is copied as the bytes
stored. An object whose answer does not say how long it is gets no more bytes than the store said it
holds when it was listed or asked: a store that sends more, or keeps sending, has the copy refused
with *The store sent a different number of bytes than it said the object holds; nothing was
kept*, so it cannot fill the disk.

## The two apps

Both apps list, view and copy the same way: the logic is in `coxswain-core`. The desktop app also
previews an object as the cursor rests on it, and shows *Cloud storage* in the sidebar and a
read-only badge above the pane. The terminal app's panel title reads
`Cloud storage/<store>/<bucket>/… [read-only · F5: copy out]`.

## config.toml

`[storage]`, read when the apps start and after a save in Settings:

| Key | Type | Default | Does |
|---|---|---|---|
| `preview_mb` | number | `16` | The largest object a preview or **F3** fetches, in megabytes |
| `stores` | list of tables | none | The stores, each a `[[storage.stores]]` table with the keys below |

Each `[[storage.stores]]`:

| Key | For | Does |
|---|---|---|
| `name` | both | The name of its folder |
| `kind` | both | `s3` or `azure` |
| `endpoint` | S3 | The server, `https://host[:port]`; empty: Amazon S3 in `region` |
| `region` | S3 | The region requests are signed for; empty: `us-east-1` |
| `bucket` | both | Only this bucket (container), for a key that may not list them all |
| `access_key_id` | S3 | The access key ID |
| `access_key_id_env` | S3 | Or the variable that holds it |
| `secret_key_env` | S3 | The variable that holds the secret access key |
| `session_token_env` | S3 | The variable that holds a session token, for temporary keys |
| `path_style` | S3 | `true`: the bucket in the path (`endpoint/bucket/key`), `false`: in the host name. Unset: in the path when `endpoint` is set |
| `connection_string_env` | Azure | The variable that holds the connection string |

Each `*_env` key names a variable, never the secret itself: a name with `=` in it (a key or a
connection string pasted in) and the system's own `PATH`, `HOME`, `USER`, `LOGNAME`, `SHELL`, `TERM`, `TMPDIR`, `LANG`, `DISPLAY` and `SSH_AUTH_SOCK` count as unset. Coxswain reads the variable once, as it loads its settings. On macOS
it then wipes the value from its own environment and removes the variable, so a sandboxed
plugin cannot read it there ([program plugins](../plugins/programs.md#the-sandbox)); a program
started from Coxswain on a Mac does not get that variable.

## Questions

#### How do I add a store?

Add a `[[storage.stores]]` table to `config.toml` (above), with its name, `kind` and server, and
set the variable it names to the secret before you start the app. **Shift+F9** then shows it as
a folder.

#### Can Coxswain change or delete anything in the store?

No. Every request it sends is a `GET`, which only reads. Moving, renaming, deleting and making
folders are refused there, and **F5** copies out only. A key with write rights is not needed: a
read-only key is the safer choice.

#### Where does my data go?

Only to the server each store names, and only while you look: a listing when you open a folder,
an object when it is previewed, viewed or copied. *Settings → Privacy and updates* lists each
store with its server under what can leave the machine. No redirect is followed, so a signed
request never goes elsewhere. See [Privacy](../reference/privacy.md).

#### Why does a large object show no preview?

A preview fetches an object only up to `preview_mb` (16 MB unless you change it), so moving the
cursor never downloads gigabytes. Copy a larger object out with **F5** and look at it there.

#### Does browsing cost money?

It can. Cloud stores charge per request and per byte sent out: each folder you open is one
request per 1,000 entries, and each preview or copy fetches its object. The last 32 objects previewed
are kept for the run, so moving back to one asks nothing again.

#### Why are some objects missing from the listing?

An object whose key would not make a name on a disk is left out: a key with an empty part
(`a//b`), with `.` or `..` as a part, and on Windows one with `\` or `:`, a device's name (`NUL`,
`CON`, `COM1`, `aux.txt`) or a dot or space at the end. A key ending in `/` is a folder's marker
that consoles make, and is shown as that folder. A folder holding such a key is not copied
whole: copy the rest of it a part at a time, or rename the key with the store's own tools.

#### Does it go through my proxy?

Yes. Requests go through the proxy that `HTTPS_PROXY`, `HTTP_PROXY` or `ALL_PROXY` names, except
for the hosts in `NO_PROXY`, as the update check and model downloads do.

#### Can I sign in with my company account (Entra ID) or a browser login?

Not yet: keys, shared access signatures and connection strings only. Drives such as OneDrive and
Google Drive are not here either; their synced folders are under [Clouds](clouds.md).

---
[← Previous: Clouds](clouds.md) · [Next: Commands, the user menu and scripts →](../commands/README.md)
