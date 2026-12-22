//! Cloud object stores as folders, read-only: `<home>/@storage` lists the stores named in
//! `[[storage.stores]]`, `<home>/@storage/<store>` its buckets (Azure: containers), and below a
//! bucket its objects, with each `/` in a key a folder. A preview or F3 fetches one object up to
//! `[storage] preview_mb`; F5 copies objects or whole folders out to a folder on disk.
//!
//! - S3 and the stores that speak its API (MinIO, Cloudflare R2, Backblaze B2, Wasabi, Hetzner,
//!   Scaleway, OVH): signed with AWS Signature Version 4, the access key from config.toml or a
//!   variable, the secret key from a variable.
//! - Azure Blob Storage and Azurite: a connection string from a variable, signed with the
//!   account key (Shared Key), or a shared access signature it holds.
//!
//! Read-only by construction: every request is a `GET` ([`get`] is the only one that reaches the
//! network), never a `PUT`, `POST` or `DELETE`. No redirect is followed, so a signed request
//! never goes to a server the user did not name. Nothing is asked of any server until the user
//! names a store and opens it.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, RwLock};
use std::time::Duration;

use hmac::{KeyInit, Mac};
use sha2::{Digest, Sha256};

use crate::config::{StorageConfig, StoreConfig};
use crate::fs::Entry;
use crate::t;

/// The last segment of the place's path: `<home>/@storage`.
pub const MARKER: &str = "@storage";

/// The most entries a folder lists (1,000 a page): past it the listing ends there.
const MAX_ENTRIES: usize = 100_000;
/// The most bytes of a listing's or an error's answer read.
const MAX_XML: u64 = 32 << 20;
/// The deepest a listing's XML may nest: S3's and Azure's are about 4 deep. Deeper is refused
/// before anything is built, so a hostile answer cannot exhaust the stack.
const MAX_XML_DEPTH: usize = 32;
/// The x-ms-version of the Azure requests.
const AZURE_VERSION: &str = "2021-08-06";
/// Azurite's well-known account and key (`UseDevelopmentStorage=true`): public, in Microsoft's
/// own documentation.
const AZURITE_ACCOUNT: &str = "devstoreaccount1";
const AZURITE_KEY: &str = "Eby8vdM02xNOcqFlqUwJPLlmEtlCDXJ1OUzFT50uSRZ6IFsuFq2UVErCz4I6tq/K1SZFPTOtr/KBHBeksoGMGw==";

static CONFIG: RwLock<Option<StorageConfig>> = RwLock::new(None);

/// The stores the apps were started with, or saved in Settings: set where config.toml is read.
pub fn configure(cfg: &StorageConfig) {
    *CONFIG.write().unwrap_or_else(|e| e.into_inner()) = Some(cfg.clone());
    *PEEKED.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn config() -> StorageConfig {
    CONFIG.read().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

/// How many stores config.toml names.
pub fn named() -> usize {
    CONFIG.read().unwrap_or_else(|e| e.into_inner()).as_ref().map_or(0, |c| c.stores.len())
}

/// Where the panels show the stores.
pub fn path() -> Option<PathBuf> {
    crate::dirs::home_dir().map(|h| h.join(MARKER))
}

/// Where in the stores a path is: all empty at the top, then the store, the bucket, and the key
/// below it (its parts joined by `/`, none at the bucket itself).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct At {
    pub store: String,
    pub bucket: String,
    pub key: String,
}

/// `path` in the stores, when it is there (and `<home>/@storage` is no real folder).
pub fn split(path: &Path) -> Option<At> {
    split_in(&path_of_root()?, path)
}

fn path_of_root() -> Option<PathBuf> {
    path()
}

fn split_in(root: &Path, path: &Path) -> Option<At> {
    let rest = path.strip_prefix(root).ok()?;
    if std::fs::symlink_metadata(root).is_ok() {
        return None;
    }
    let mut parts = vec![];
    for c in rest.components() {
        match c {
            Component::Normal(s) => parts.push(s.to_str()?.to_string()),
            _ => return None,
        }
    }
    let mut it = parts.into_iter();
    let store = it.next().unwrap_or_default();
    let bucket = it.next().unwrap_or_default();
    let key = it.collect::<Vec<_>>().join("/");
    Some(At { store, bucket, key })
}

/// Whether `path` is the stores' place or in it: read-only, nothing is put there.
pub fn inside(path: &Path) -> bool {
    split(path).is_some()
}

/// Whether `path` is an object or folder in a store (and not the list of stores, a store's list
/// of buckets or a bucket): what a preview can fetch.
pub fn in_bucket(path: &Path) -> bool {
    split(path).is_some_and(|at| !at.key.is_empty())
}

/// The path of the place's `store`, `bucket` and `key`.
pub fn path_in(root: &Path, at: &At) -> PathBuf {
    let mut p = root.to_path_buf();
    for part in [at.store.as_str(), at.bucket.as_str()].into_iter().chain(at.key.split('/')) {
        if !part.is_empty() {
            p.push(part);
        }
    }
    p
}

// ---------------------------------------------------------------- what the apps show

/// A store as Settings and the go-to list show it: its name, its kind, the server it asks (where
/// its requests go), and why it cannot be opened, if it cannot.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Shown {
    pub name: String,
    pub kind: String,
    pub host: String,
    pub problem: Option<String>,
}

/// Every store named in config.toml, as Settings shows it.
pub fn shown(cfg: &StorageConfig) -> Vec<Shown> {
    cfg.stores
        .iter()
        .map(|s| {
            let client = Client::of(s);
            Shown {
                name: s.name.clone(),
                kind: s.kind.clone(),
                host: host_of(s),
                problem: client.err().map(|e| e.to_string()),
            }
        })
        .collect()
}

/// The server a store's requests go to, as `host[:port]`.
pub fn host_of(s: &StoreConfig) -> String {
    match s.kind.as_str() {
        "azure" => azure_conn(s).map(|c| Endpoint::parse(&c.blob).host).unwrap_or_else(|_| "*.blob.core.windows.net".into()),
        _ => s3_endpoint(s).host,
    }
}

// ---------------------------------------------------------------- listing

/// The entries of `dir` in the stores, as `fs::list` gives a folder: `..` first.
pub fn list(dir: &Path) -> io::Result<Vec<Entry>> {
    let root = path_of_root().ok_or_else(|| io::Error::other(t!("storage.no_home")))?;
    list_in(&config(), &root, dir)
}

fn list_in(cfg: &StorageConfig, root: &Path, dir: &Path) -> io::Result<Vec<Entry>> {
    let at = split_in(root, dir).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "not in the cloud storage"))?;
    let up = dir.parent().map(Path::to_path_buf).unwrap_or_default();
    let mut out = vec![Entry { name: "..".into(), path: up, is_dir: true, ..Entry::default() }];
    let folder = |name: &str, modified: u64| Entry { name: name.to_string(), path: dir.join(name), is_dir: true, modified, ..Entry::default() };
    if at.store.is_empty() {
        out.extend(cfg.stores.iter().filter(|s| usable_name(&s.name)).map(|s| folder(&s.name, 0)));
        return Ok(out);
    }
    let store = store_of(cfg, &at.store)?;
    let client = Client::of(store)?;
    if at.bucket.is_empty() {
        if !store.bucket.is_empty() {
            out.push(folder(&store.bucket, 0));
            return Ok(out);
        }
        out.extend(client.buckets()?.into_iter().filter(|(b, _)| usable_name(b)).map(|(b, t)| folder(&b, t)));
        return Ok(out);
    }
    let prefix = if at.key.is_empty() { String::new() } else { format!("{}/", at.key) };
    let (folders, objects) = client.list(&at.bucket, &prefix, true)?;
    for p in folders {
        let name = p.strip_prefix(&prefix).unwrap_or(&p).trim_end_matches('/');
        if usable_name(name) {
            out.push(folder(name, 0));
        }
    }
    for o in objects {
        let name = o.key.strip_prefix(&prefix).unwrap_or(&o.key);
        // A key that ends in `/` is a folder's marker, made by consoles; not a file.
        if usable_name(name) {
            out.push(Entry { name: name.to_string(), path: dir.join(name), size: o.size, modified: o.modified, ..Entry::default() });
        }
    }
    Ok(out)
}

/// A name that can be one part of a path, here and where a copy lands: not empty, `.` or `..`,
/// and no separator in it (a key `a//b` or `a/../b` is left out of the listing).
fn usable_name(name: &str) -> bool {
    !(name.is_empty() || name == "." || name == ".." || name.contains('/') || cfg!(windows) && (name.contains('\\') || name.contains(':')) || name.contains('\0'))
}

fn store_of<'a>(cfg: &'a StorageConfig, name: &str) -> io::Result<&'a StoreConfig> {
    cfg.stores.iter().find(|s| s.name == name).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, t!("storage.no_store", "name" => name)))
}

// ---------------------------------------------------------------- reading

/// Copies fetched to look at this run, by path, so moving the cursor back fetches nothing.
static PEEKED: Mutex<Option<HashMap<PathBuf, PathBuf>>> = Mutex::new(None);

/// A copy of an object to look at (the preview, F3), as `archive::peek` makes one of a file in
/// an archive: fetched whole when it is at most `[storage] preview_mb`, else refused (copy it
/// out with F5).
pub fn peek(path: &Path) -> io::Result<PathBuf> {
    if let Some(copy) = PEEKED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().get(path).filter(|c| c.is_file()) {
        return Ok(copy.clone());
    }
    let root = path_of_root().ok_or_else(|| io::Error::other(t!("storage.no_home")))?;
    let cfg = config();
    let bytes = read_in(&cfg, &root, path)?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let copy = crate::archive::peek_write(path, &name, &bytes)?;
    PEEKED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().insert(path.to_path_buf(), copy.clone());
    Ok(copy)
}

/// The bytes of the object at `path`, when it is at most `preview_mb`.
fn read_in(cfg: &StorageConfig, root: &Path, path: &Path) -> io::Result<Vec<u8>> {
    let at = split_in(root, path).filter(|at| !at.key.is_empty()).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not an object in a cloud store"))?;
    let store = store_of(cfg, &at.store)?;
    let max = cfg.preview_mb.max(1) << 20;
    let mut res = Client::of(store)?.get(&at.bucket, &at.key, Some(max))?;
    // 206 with the range, or 200 from a server that sends it all: never more than `max` read.
    if let Some(total) = res.total.filter(|&t| t > max) {
        return Err(too_large(&at.key, total, max));
    }
    let mut bytes = vec![];
    (&mut res.body).take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(too_large(&at.key, bytes.len() as u64, max));
    }
    Ok(bytes)
}

fn too_large(key: &str, size: u64, max: u64) -> io::Error {
    let name = key.rsplit('/').next().unwrap_or(key);
    io::Error::new(io::ErrorKind::FileTooLarge, t!("storage.too_large", "name" => name, "size" => crate::settings::human(size), "max" => crate::settings::human(max)))
}

/// Copy an object, or a folder of them (a whole bucket too), out of the stores to `dest`, as
/// `fs::copy` would: into it when it is a folder. Returns where it landed; what was written is
/// removed when it fails. Nothing in the store changes.
pub fn copy_out(src: &Path, dest: &Path) -> io::Result<PathBuf> {
    let root = path_of_root().ok_or_else(|| io::Error::other(t!("storage.no_home")))?;
    copy_out_in(&config(), &root, src, dest)
}

fn copy_out_in(cfg: &StorageConfig, root: &Path, src: &Path, dest: &Path) -> io::Result<PathBuf> {
    let at = split_in(root, src).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "not in the cloud storage"))?;
    if at.bucket.is_empty() {
        return Err(io::Error::new(io::ErrorKind::Unsupported, t!("storage.copy_bucket")));
    }
    let name = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if !usable_name(&name) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, t!("err.nothing_to_copy")));
    }
    let to = if dest.is_dir() { dest.join(&name) } else { dest.to_path_buf() };
    if std::fs::symlink_metadata(&to).is_ok() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, t!("err.exists", "path" => to.display())));
    }
    let client = Client::of(store_of(cfg, &at.store)?)?;
    let tmp = crate::fs::beside(&to);
    let r = copy_to(&client, &at, &tmp).and_then(|()| crate::fs::put(&tmp, &to));
    if r.is_err() {
        let _ = if tmp.is_dir() { std::fs::remove_dir_all(&tmp) } else { std::fs::remove_file(&tmp) };
    }
    r.map(|()| to)
}

/// `at` written at `to`: the object of that key, else (none there) the folder of that prefix.
fn copy_to(client: &Client, at: &At, to: &Path) -> io::Result<()> {
    if !at.key.is_empty() {
        match client.get(&at.bucket, &at.key, None) {
            Ok(res) => return download(res, to),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    let prefix = if at.key.is_empty() { String::new() } else { format!("{}/", at.key) };
    let (_, objects) = client.list(&at.bucket, &prefix, false)?;
    if objects.is_empty() && !at.key.is_empty() {
        return Err(io::Error::new(io::ErrorKind::NotFound, t!("storage.gone", "name" => at.key)));
    }
    std::fs::create_dir(to)?;
    for o in objects {
        let rel = o.key.strip_prefix(&prefix).unwrap_or(&o.key);
        // A folder's marker (`a/`), and a key that would land outside the folder or under a
        // name no disk takes, are left out.
        let parts: Vec<&str> = rel.split('/').collect();
        let Some((file, dirs)) = parts.split_last() else { continue };
        if file.is_empty() || !parts.iter().all(|p| usable_name(p)) {
            continue;
        }
        let mut dir = to.to_path_buf();
        for d in dirs {
            dir.push(d);
            if !dir.is_dir() {
                std::fs::create_dir(&dir)?;
            }
        }
        let res = client.get(&at.bucket, &o.key, None)?;
        download(res, &dir.join(file))?;
    }
    Ok(())
}

/// The object's bytes written to a new file `to`, all of them or an error.
fn download(mut res: Got, to: &Path) -> io::Result<()> {
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).open(to)?;
    let n = io::copy(&mut res.body, &mut f)?;
    if res.length.is_some_and(|l| l != n) {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, t!("storage.cut_short")));
    }
    f.flush()?;
    crate::fs::sync_file(&f)
}

// ---------------------------------------------------------------- the stores' APIs

/// An object in a listing: its whole key, size and last change (seconds since the epoch).
#[derive(Clone, Debug, PartialEq)]
struct Object {
    key: String,
    size: u64,
    modified: u64,
}

/// A store, ready to be asked.
enum Client {
    S3(S3),
    Azure(Azure),
}

impl Client {
    fn of(s: &StoreConfig) -> io::Result<Client> {
        match s.kind.as_str() {
            "s3" => Ok(Client::S3(S3::of(s)?)),
            "azure" => Ok(Client::Azure(Azure { conn: azure_conn(s)? })),
            k => Err(io::Error::new(io::ErrorKind::InvalidInput, t!("storage.bad_kind", "name" => s.name, "kind" => k))),
        }
    }

    /// The buckets (containers), with when each was made or last changed.
    fn buckets(&self) -> io::Result<Vec<(String, u64)>> {
        match self {
            Client::S3(c) => c.buckets(),
            Client::Azure(c) => c.containers(),
        }
    }

    /// The folders (each prefix, ending in `/`) and objects below `prefix`; `folders`: one
    /// level, else every object below it.
    fn list(&self, bucket: &str, prefix: &str, folders: bool) -> io::Result<(Vec<String>, Vec<Object>)> {
        match self {
            Client::S3(c) => c.list(bucket, prefix, folders),
            Client::Azure(c) => c.list(bucket, prefix, folders),
        }
    }

    /// An object's bytes, its first `max` only when given.
    fn get(&self, bucket: &str, key: &str, max: Option<u64>) -> io::Result<Got> {
        let range = max.map(|m| format!("bytes=0-{}", m.saturating_sub(1)));
        let res = match self {
            Client::S3(c) => get(&c.object(bucket, key, range.as_deref(), now())),
            Client::Azure(c) => get(&c.blob(bucket, key, range.as_deref(), now())),
        };
        match res {
            // An empty object has no first byte to give.
            Err(e) if e.kind() == io::ErrorKind::Other && e.to_string().contains("InvalidRange") => Ok(Got { body: Box::new(io::empty()), total: Some(0), length: Some(0) }),
            r => r,
        }
    }
}

/// A request: its URL and the headers it is signed with.
#[derive(Clone, Debug, PartialEq)]
struct Req {
    url: String,
    headers: Vec<(String, String)>,
}

/// An answer's body, the object's whole size (from `Content-Range`, else `Content-Length`) and
/// how many bytes this answer holds.
struct Got {
    body: Box<dyn Read + Send>,
    total: Option<u64>,
    length: Option<u64>,
}

fn now() -> jiff::Timestamp {
    jiff::Timestamp::now()
}

fn agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| {
        crate::meaning::agent(|b| {
            b.http_status_as_error(false)
                // A signed request goes only where the user said.
                .max_redirects(0)
                .timeout_connect(Some(Duration::from_secs(15)))
                .timeout_recv_response(Some(Duration::from_secs(60)))
        })
    })
}

/// The one request that reaches the network: a `GET`. An answer other than 2xx is an error
/// with the store's own code and message.
fn get(req: &Req) -> io::Result<Got> {
    let mut r = agent().get(&req.url);
    for (k, v) in &req.headers {
        r = r.header(k, v);
    }
    let res = r.call().map_err(|e| io::Error::other(t!("storage.unreachable", "why" => redact(&e.to_string()))))?;
    let status = res.status().as_u16();
    let header = |name: &str| res.headers().get(name).and_then(|v| v.to_str().ok()).map(str::to_string);
    let length = header("content-length").and_then(|l| l.parse().ok());
    // `bytes 0-99/1234`: the whole object is 1234 bytes.
    let total = header("content-range").and_then(|r| r.rsplit('/').next().and_then(|t| t.parse().ok())).or(if status == 200 { length } else { None });
    let mut body = res.into_body();
    if (200..300).contains(&status) {
        return Ok(Got { body: Box::new(body.into_reader()), total, length });
    }
    let text = body.with_config().limit(64 << 10).read_to_string().unwrap_or_default();
    let tree = Xml::parse(&text);
    let code = tree.as_ref().and_then(|t| t.find("Code")).map(|c| c.text.clone()).unwrap_or_default();
    let message = tree.as_ref().and_then(|t| t.find("Message")).map(|c| c.text.clone()).unwrap_or_default();
    let kind = match status {
        404 => io::ErrorKind::NotFound,
        401 | 403 => io::ErrorKind::PermissionDenied,
        _ => io::ErrorKind::Other,
    };
    let why = [code.as_str(), message.as_str()].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(": ");
    Err(io::Error::new(kind, t!("storage.refused", "status" => status, "why" => if why.is_empty() { status.to_string() } else { why })))
}

/// `text` with any URL's query left out: a shared access signature is a secret, and an error
/// that names the URL is shown on the status line.
fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut skipping = false;
    for c in text.chars() {
        match c {
            '?' => {
                skipping = true;
                out.push_str("?…");
            }
            c if skipping && (c.is_whitespace() || c == '"' || c == '\'' || c == ')' || c == ']') => {
                skipping = false;
                out.push(c);
            }
            _ if skipping => {}
            c => out.push(c),
        }
    }
    out
}

/// A listing's XML, read whole (to `MAX_XML`).
fn get_xml(req: &Req) -> io::Result<Xml> {
    let mut text = String::new();
    get(req)?.body.take(MAX_XML).read_to_string(&mut text)?;
    Xml::parse(&text).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, t!("storage.bad_answer")))
}

/// The secret in the environment variable `var`; an error naming it when it is not set.
fn secret(store: &str, var: &str) -> io::Result<String> {
    #[cfg(test)]
    if let Some(v) = tests::SECRETS.lock().unwrap().get(var) {
        return Ok(v.clone());
    }
    if var.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, t!("storage.no_env", "name" => store)));
    }
    std::env::var(var).ok().filter(|v| !v.is_empty()).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, t!("storage.env_unset", "name" => store, "var" => var)))
}

// ---------------------------------------------------------------- URLs

/// A server as `scheme://host[:port]/path`, the port left out where it is the scheme's own.
#[derive(Clone, Debug, PartialEq)]
struct Endpoint {
    scheme: String,
    host: String,
    path: String,
}

impl Endpoint {
    fn parse(url: &str) -> Endpoint {
        let (scheme, rest) = url.trim().split_once("://").unwrap_or(("https", url.trim()));
        let scheme = scheme.to_ascii_lowercase();
        let (host, path) = rest.split_once('/').map_or((rest, ""), |(h, p)| (h, p));
        let host = host.rsplit_once('@').map_or(host, |(_, h)| h).to_ascii_lowercase();
        let host = match (scheme.as_str(), host.rsplit_once(':')) {
            ("https", Some((h, "443"))) | ("http", Some((h, "80"))) => h.to_string(),
            _ => host,
        };
        let path = path.trim_matches('/');
        Endpoint { scheme, host, path: if path.is_empty() { String::new() } else { format!("/{path}") } }
    }

    fn url(&self, path: &str, query: &str) -> String {
        let q = if query.is_empty() { String::new() } else { format!("?{query}") };
        format!("{}://{}{path}{q}", self.scheme, self.host)
    }
}

/// RFC 3986 percent-encoding as both APIs sign it: letters, digits and `-._~` stay, `/` too when
/// `slash`.
fn encode(s: &str, slash: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) || slash && b == b'/' {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Query parameters, sorted by name, as `a=b&c=d`.
fn query(params: &[(&str, &str)]) -> String {
    let mut p: Vec<(String, String)> = params.iter().map(|(k, v)| (encode(k, false), encode(v, false))).collect();
    p.sort();
    p.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("&")
}

fn hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut m = hmac::Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes a key of any length");
    m.update(data);
    m.finalize().into_bytes().to_vec()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------- S3

struct S3 {
    endpoint: Endpoint,
    region: String,
    path_style: bool,
    key_id: String,
    secret: String,
    token: Option<String>,
}

fn s3_endpoint(s: &StoreConfig) -> Endpoint {
    if s.endpoint.trim().is_empty() {
        Endpoint::parse(&format!("https://s3.{}.amazonaws.com", region_of(s)))
    } else {
        Endpoint::parse(&s.endpoint)
    }
}

fn region_of(s: &StoreConfig) -> String {
    if s.region.trim().is_empty() { "us-east-1".into() } else { s.region.trim().to_string() }
}

/// The SHA-256 of an empty body: a GET's.
const EMPTY_SHA256: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

impl S3 {
    fn of(s: &StoreConfig) -> io::Result<S3> {
        let key_id = if s.access_key_id.is_empty() { secret(&s.name, &s.access_key_id_env)? } else { s.access_key_id.clone() };
        let token = if s.session_token_env.is_empty() { None } else { Some(secret(&s.name, &s.session_token_env)?) };
        Ok(S3 {
            endpoint: s3_endpoint(s),
            region: region_of(s),
            path_style: s.path_style.unwrap_or(!s.endpoint.trim().is_empty()),
            key_id,
            secret: secret(&s.name, &s.secret_key_env)?,
            token,
        })
    }

    /// The server and the path of `key` in `bucket` (none: the bucket itself, or with no bucket
    /// the list of buckets).
    fn place(&self, bucket: &str, key: &str) -> (Endpoint, String) {
        let key = encode(key, true);
        if bucket.is_empty() {
            return (self.endpoint.clone(), format!("{}/", self.endpoint.path));
        }
        if self.path_style {
            (self.endpoint.clone(), format!("{}/{}/{key}", self.endpoint.path, encode(bucket, false)))
        } else {
            let host = format!("{bucket}.{}", self.endpoint.host);
            (Endpoint { host, ..self.endpoint.clone() }, format!("{}/{key}", self.endpoint.path))
        }
    }

    fn object(&self, bucket: &str, key: &str, range: Option<&str>, at: jiff::Timestamp) -> Req {
        let (ep, path) = self.place(bucket, key);
        self.sign(&ep, &path, "", range, at)
    }

    /// A GET signed with Signature Version 4 (the payload an empty body's hash).
    fn sign(&self, ep: &Endpoint, path: &str, query: &str, range: Option<&str>, at: jiff::Timestamp) -> Req {
        let stamp = at.strftime("%Y%m%dT%H%M%SZ").to_string();
        let day = &stamp[..8];
        let mut headers = vec![("host".to_string(), ep.host.clone()), ("x-amz-content-sha256".into(), EMPTY_SHA256.into()), ("x-amz-date".into(), stamp.clone())];
        if let Some(r) = range {
            headers.push(("range".into(), r.to_string()));
        }
        if let Some(t) = &self.token {
            headers.push(("x-amz-security-token".into(), t.clone()));
        }
        headers.sort();
        let canonical_headers: String = headers.iter().map(|(k, v)| format!("{k}:{}\n", v.trim())).collect();
        let signed = headers.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>().join(";");
        let canonical = format!("GET\n{path}\n{query}\n{canonical_headers}\n{signed}\n{EMPTY_SHA256}");
        let scope = format!("{day}/{}/s3/aws4_request", self.region);
        let to_sign = format!("AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{}", hex(&Sha256::digest(canonical.as_bytes())));
        let mut k = hmac(format!("AWS4{}", self.secret).as_bytes(), day.as_bytes());
        for part in [self.region.as_str(), "s3", "aws4_request"] {
            k = hmac(&k, part.as_bytes());
        }
        let signature = hex(&hmac(&k, to_sign.as_bytes()));
        // ureq sends Host itself, from the URL.
        headers.retain(|(k, _)| k != "host");
        headers.push(("authorization".into(), format!("AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed}, Signature={signature}", self.key_id)));
        Req { url: ep.url(path, query), headers }
    }

    fn buckets(&self) -> io::Result<Vec<(String, u64)>> {
        let (ep, path) = self.place("", "");
        let xml = get_xml(&self.sign(&ep, &path, "", None, now()))?;
        Ok(xml.all("Bucket").map(|b| (b.text_of("Name"), b.find("CreationDate").map_or(0, |d| iso_secs(&d.text)))).collect())
    }

    fn list(&self, bucket: &str, prefix: &str, folders: bool) -> io::Result<(Vec<String>, Vec<Object>)> {
        let (ep, path) = self.place(bucket, "");
        let (mut dirs, mut objects, mut token) = (vec![], vec![], String::new());
        loop {
            let mut params = vec![("list-type", "2"), ("prefix", prefix)];
            if folders {
                params.push(("delimiter", "/"));
            }
            if !token.is_empty() {
                params.push(("continuation-token", &token));
            }
            let xml = get_xml(&self.sign(&ep, &path, &query(&params), None, now()))?;
            dirs.extend(xml.all("CommonPrefixes").map(|p| p.text_of("Prefix")));
            objects.extend(xml.all("Contents").map(|c| Object { key: c.text_of("Key"), size: c.text_of("Size").parse().unwrap_or(0), modified: c.find("LastModified").map_or(0, |d| iso_secs(&d.text)) }));
            let next = xml.find("NextContinuationToken").map(|t| t.text.clone()).unwrap_or_default();
            if xml.text_of("IsTruncated") != "true" || next.is_empty() || next == token || dirs.len() + objects.len() >= MAX_ENTRIES {
                return Ok((dirs, objects));
            }
            token = next;
        }
    }
}

// ---------------------------------------------------------------- Azure

/// An Azure storage account, from its connection string.
#[derive(Clone, Debug, PartialEq)]
struct Conn {
    account: String,
    /// The account key, decoded; none with a shared access signature.
    key: Option<Vec<u8>>,
    /// The shared access signature, as a query (`sv=…&sig=…`).
    sas: Option<String>,
    /// The Blob service's URL, with the account in its path for Azurite.
    blob: String,
}

struct Azure {
    conn: Conn,
}

fn azure_conn(s: &StoreConfig) -> io::Result<Conn> {
    parse_conn(&secret(&s.name, &s.connection_string_env)?).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, t!("storage.bad_connection", "name" => s.name)))
}

/// A connection string's parts: `AccountName`, `AccountKey` or `SharedAccessSignature`,
/// `BlobEndpoint` or `DefaultEndpointsProtocol` and `EndpointSuffix`; `UseDevelopmentStorage`.
fn parse_conn(text: &str) -> Option<Conn> {
    let parts: HashMap<String, String> = text.split(';').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())).collect();
    let part = |k: &str| parts.get(k).filter(|v| !v.is_empty()).cloned();
    if part("usedevelopmentstorage").is_some_and(|v| v.eq_ignore_ascii_case("true")) {
        return Some(Conn {
            account: AZURITE_ACCOUNT.into(),
            key: base64_decode(AZURITE_KEY),
            sas: None,
            blob: format!("http://127.0.0.1:10000/{AZURITE_ACCOUNT}"),
        });
    }
    let sas = part("sharedaccesssignature").map(|s| s.trim_start_matches('?').to_string());
    let key = match part("accountkey") {
        Some(k) => Some(base64_decode(&k)?),
        None => None,
    };
    if key.is_none() && sas.is_none() {
        return None;
    }
    let blob = match part("blobendpoint") {
        Some(b) => b.trim_end_matches('/').to_string(),
        None => format!("{}://{}.blob.{}", part("defaultendpointsprotocol").unwrap_or("https".into()), part("accountname")?, part("endpointsuffix").unwrap_or("core.windows.net".into())),
    };
    // With a BlobEndpoint and a SAS the account's name need not be given: it is the host's first
    // label, or Azurite's path.
    let account = part("accountname").or_else(|| {
        let ep = Endpoint::parse(&blob);
        Some(if ep.path.is_empty() { ep.host.split('.').next()?.to_string() } else { ep.path.trim_start_matches('/').to_string() })
    })?;
    Some(Conn { account, key, sas, blob })
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.decode(s.trim()).ok()
}

impl Azure {
    fn blob(&self, container: &str, name: &str, range: Option<&str>, at: jiff::Timestamp) -> Req {
        let path = format!("/{}/{}", encode(container, false), encode(name, true));
        self.sign(&path, &[], range, at)
    }

    /// A GET with the account key's Shared Key signature, or the shared access signature.
    /// `params`: the query, not encoded.
    fn sign(&self, path: &str, params: &[(&str, &str)], range: Option<&str>, at: jiff::Timestamp) -> Req {
        let ep = Endpoint::parse(&self.conn.blob);
        let path = format!("{}{path}", ep.path);
        let date = jiff::fmt::rfc2822::DateTimePrinter::new().timestamp_to_rfc9110_string(&at).unwrap_or_default();
        let mut headers = vec![("x-ms-date".to_string(), date), ("x-ms-version".into(), AZURE_VERSION.into())];
        if let Some(r) = range {
            headers.push(("x-ms-range".into(), r.to_string()));
        }
        headers.sort();
        let mut q = query(params);
        if let Some(key) = &self.conn.key {
            let canonical_headers: String = headers.iter().map(|(k, v)| format!("{k}:{}\n", v.trim())).collect();
            let mut resource = format!("/{}{path}", self.conn.account);
            let mut sorted: Vec<(String, &str)> = params.iter().map(|(k, v)| (k.to_ascii_lowercase(), *v)).collect();
            sorted.sort();
            for (k, v) in sorted {
                resource.push_str(&format!("\n{k}:{v}"));
            }
            // VERB, then Content-Encoding … Range (eleven, all empty for a GET with x-ms-date).
            let to_sign = format!("GET\n\n\n\n\n\n\n\n\n\n\n\n{canonical_headers}{resource}");
            use base64::Engine;
            let sig = base64::engine::general_purpose::STANDARD.encode(hmac(key, to_sign.as_bytes()));
            headers.push(("authorization".into(), format!("SharedKey {}:{sig}", self.conn.account)));
        } else if let Some(sas) = &self.conn.sas {
            q = if q.is_empty() { sas.clone() } else { format!("{q}&{sas}") };
        }
        Req { url: ep.url(&path, &q), headers }
    }

    fn containers(&self) -> io::Result<Vec<(String, u64)>> {
        let mut out = vec![];
        let mut marker = String::new();
        loop {
            let mut params = vec![("comp", "list")];
            if !marker.is_empty() {
                params.push(("marker", &marker));
            }
            let xml = get_xml(&self.sign("/", &params, None, now()))?;
            out.extend(xml.all("Container").map(|c| (c.text_of("Name"), c.find("Last-Modified").map_or(0, |d| http_secs(&d.text)))));
            let next = xml.text_of("NextMarker");
            if next.is_empty() || next == marker || out.len() >= MAX_ENTRIES {
                return Ok(out);
            }
            marker = next;
        }
    }

    fn list(&self, container: &str, prefix: &str, folders: bool) -> io::Result<(Vec<String>, Vec<Object>)> {
        let path = format!("/{}", encode(container, false));
        let (mut dirs, mut objects, mut marker) = (vec![], vec![], String::new());
        loop {
            let mut params = vec![("restype", "container"), ("comp", "list"), ("prefix", prefix)];
            if folders {
                params.push(("delimiter", "/"));
            }
            if !marker.is_empty() {
                params.push(("marker", &marker));
            }
            let xml = get_xml(&self.sign(&path, &params, None, now()))?;
            dirs.extend(xml.all("BlobPrefix").map(|p| p.text_of("Name")));
            objects.extend(xml.all("Blob").map(|b| Object { key: b.text_of("Name"), size: b.find("Content-Length").map_or(0, |l| l.text.parse().unwrap_or(0)), modified: b.find("Last-Modified").map_or(0, |d| http_secs(&d.text)) }));
            let next = xml.text_of("NextMarker");
            if next.is_empty() || next == marker || dirs.len() + objects.len() >= MAX_ENTRIES {
                return Ok((dirs, objects));
            }
            marker = next;
        }
    }
}

/// `2009-10-12T17:50:30.000Z` as seconds since the epoch.
fn iso_secs(s: &str) -> u64 {
    s.trim().parse::<jiff::Timestamp>().map_or(0, |t| t.as_second().max(0) as u64)
}

/// `Wed, 09 Sep 2009 09:20:02 GMT` as seconds since the epoch.
fn http_secs(s: &str) -> u64 {
    jiff::fmt::rfc2822::DateTimeParser::new().parse_timestamp(s.trim()).map_or(0, |t| t.as_second().max(0) as u64)
}

// ---------------------------------------------------------------- XML

/// An element of a listing's XML: its name (without a namespace), text and children.
#[derive(Clone, Debug, Default)]
struct Xml {
    name: String,
    text: String,
    children: Vec<Xml>,
}

impl Xml {
    /// The answer's root element; none when it is no XML or nests deeper than `MAX_XML_DEPTH`
    /// (the caller says the answer could not be read). A DTD ends it: no store sends one, and
    /// refusing it rules out entity expansion.
    fn parse(text: &str) -> Option<Xml> {
        use quick_xml::events::Event;
        let mut r = quick_xml::Reader::from_str(text);
        let mut stack: Vec<Xml> = vec![];
        let mut root = None;
        loop {
            match r.read_event().ok()? {
                Event::Start(_) if stack.len() >= MAX_XML_DEPTH => return None,
                Event::Start(e) => stack.push(Xml { name: e.local_name().as_ref().to_string(), ..Xml::default() }),
                Event::Empty(e) => {
                    let el = Xml { name: e.local_name().as_ref().to_string(), ..Xml::default() };
                    match stack.last_mut() {
                        Some(p) => p.children.push(el),
                        None => root = Some(el),
                    }
                }
                Event::End(_) => {
                    let mut el = stack.pop()?;
                    el.text = el.text.trim().to_string();
                    match stack.last_mut() {
                        Some(p) => p.children.push(el),
                        None => root = Some(el),
                    }
                }
                Event::Text(t) => {
                    if let Some(el) = stack.last_mut() {
                        el.text.push_str(&t.xml_content(quick_xml::XmlVersion::Implicit1_0));
                    }
                }
                Event::CData(t) => {
                    if let Some(el) = stack.last_mut() {
                        el.text.push_str(&t);
                    }
                }
                Event::GeneralRef(g) => {
                    if let Some(el) = stack.last_mut() {
                        match g.resolve_char_ref() {
                            Ok(Some(c)) => el.text.push(c),
                            _ => el.text.push_str(quick_xml::escape::resolve_xml_entity(&g).unwrap_or_default()),
                        }
                    }
                }
                Event::DocType(_) => return None,
                Event::Eof => break,
                _ => {}
            }
        }
        root
    }

    /// Every element named `name` at any depth, in order.
    fn all<'a>(&'a self, name: &'a str) -> Box<dyn Iterator<Item = &'a Xml> + 'a> {
        Box::new(self.children.iter().flat_map(move |c| std::iter::once(c).filter(move |c| c.name == name).chain(c.all(name))))
    }

    /// The first element named `name` at any depth: itself too.
    fn find(&self, name: &str) -> Option<&Xml> {
        if self.name == name {
            return Some(self);
        }
        self.children.iter().find_map(|c| c.find(name))
    }

    fn text_of(&self, name: &str) -> String {
        self.children.iter().find(|c| c.name == name).map(|c| c.text.clone()).unwrap_or_default()
    }
}

#[cfg(test)]
pub(crate) mod tests;
