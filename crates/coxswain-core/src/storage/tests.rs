//! The stores against fakes in this process: an S3 server and an Azure Blob server on
//! 127.0.0.1, each checking every request's signature and that it is a GET. No real network.

use super::*;
use std::collections::BTreeMap;
use std::io::BufRead;
use std::net::TcpListener;
use std::sync::{Arc, LazyLock};

/// Secrets the tests hand out by variable name, in place of the environment.
pub(crate) static SECRETS: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);

fn set_secret(var: &str, value: &str) {
    SECRETS.lock().unwrap().insert(var.into(), value.into());
}

/// A request as the fake saw it: the path and query still encoded.
#[derive(Clone, Debug)]
struct Seen {
    method: String,
    path: String,
    query: String,
    headers: HashMap<String, String>,
}

impl Seen {
    fn param(&self, name: &str) -> Option<String> {
        self.query.split('&').filter_map(|p| p.split_once('=')).find(|(k, _)| *k == name).map(|(_, v)| decode(v))
    }
}

fn decode(s: &str) -> String {
    String::from_utf8(crate::fs::percent_decode(s.as_bytes())).unwrap()
}

type Answer = (u16, Vec<(String, String)>, Vec<u8>);

/// A server on 127.0.0.1 that answers each request with `answer`, and the requests it saw.
fn serve(answer: impl Fn(&Seen) -> Answer + Send + Sync + 'static) -> (String, Arc<Mutex<Vec<Seen>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let seen = Arc::new(Mutex::new(vec![]));
    let log = seen.clone();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut conn) = conn else { continue };
            let mut r = io::BufReader::new(conn.try_clone().unwrap());
            let mut line = String::new();
            if r.read_line(&mut line).is_err() {
                continue;
            }
            let mut words = line.split_whitespace();
            let method = words.next().unwrap_or_default().to_string();
            let target = words.next().unwrap_or_default().to_string();
            let mut headers = HashMap::new();
            loop {
                let mut h = String::new();
                if r.read_line(&mut h).unwrap_or(0) == 0 || h.trim().is_empty() {
                    break;
                }
                if let Some((k, v)) = h.split_once(':') {
                    headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
                }
            }
            let (path, query) = target.split_once('?').map_or((target.clone(), String::new()), |(p, q)| (p.to_string(), q.to_string()));
            let s = Seen { method, path, query, headers };
            log.lock().unwrap().push(s.clone());
            let (status, hs, body) = answer(&s);
            let mut out = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
            for (k, v) in hs {
                out += &format!("{k}: {v}\r\n");
            }
            out += "\r\n";
            let _ = conn.write_all(out.as_bytes());
            let _ = conn.write_all(&body);
        }
    });
    (addr, seen)
}

fn xml(body: String) -> Answer {
    (200, vec![("Content-Type".into(), "application/xml".into())], body.into_bytes())
}

fn error(status: u16, code: &str) -> Answer {
    (status, vec![], format!("<?xml version=\"1.0\"?><Error><Code>{code}</Code><Message>{code} here</Message></Error>").into_bytes())
}

/// An object's bytes, or the part a `bytes=a-b` range asks for.
fn object(bytes: &[u8], range: Option<&String>) -> Answer {
    let Some(r) = range.and_then(|r| r.strip_prefix("bytes=")) else { return (200, vec![], bytes.to_vec()) };
    let (a, b) = r.split_once('-').unwrap();
    let (a, b): (usize, usize) = (a.parse().unwrap(), b.parse().unwrap());
    if a >= bytes.len() {
        return error(416, "InvalidRange");
    }
    let b = b.min(bytes.len() - 1);
    (206, vec![("Content-Range".into(), format!("bytes {a}-{b}/{}", bytes.len()))], bytes[a..=b].to_vec())
}

/// The bucket's objects, the keys below `prefix` grouped at `delimiter`: (folders, objects).
fn group<'a>(objects: &'a BTreeMap<String, Vec<u8>>, prefix: &str, delimiter: Option<&str>) -> Vec<(String, Option<&'a Vec<u8>>)> {
    let mut out: Vec<(String, Option<&Vec<u8>>)> = vec![];
    for (k, v) in objects.range(prefix.to_string()..).take_while(|(k, _)| k.starts_with(prefix)) {
        let rest = &k[prefix.len()..];
        match delimiter.and_then(|d| rest.find(d)) {
            Some(i) => {
                let p = format!("{prefix}{}/", &rest[..i]);
                if out.last().is_none_or(|(l, _)| *l != p) {
                    out.push((p, None));
                }
            }
            None => out.push((k.clone(), Some(v))),
        }
    }
    out
}

fn files() -> BTreeMap<String, Vec<u8>> {
    let mut f = BTreeMap::new();
    for (k, v) in [
        ("readme.txt", b"hello\n".to_vec()),
        ("big.bin", vec![7u8; 3 << 20]),
        ("empty.txt", vec![]),
        ("docs/", vec![]),
        ("docs/a.md", b"# A\n".to_vec()),
        ("docs/b.md", b"# B\n".to_vec()),
        ("docs/deep/c.txt", b"c".to_vec()),
        ("docs/../evil.txt", b"evil".to_vec()),
        ("docs//twice.txt", b"x".to_vec()),
        ("photos/ø 1+2.jpg", b"jpeg".to_vec()),
        // A file and a folder of one name; an empty object as a folder's marker (Azure's
        // hierarchical namespace); one whose every answer is a 416.
        ("both", b"abc".to_vec()),
        ("both/x.txt", b"x".to_vec()),
        ("hns", vec![]),
        ("hns/y.txt", b"y".to_vec()),
        ("odd416", b"z".to_vec()),
    ] {
        f.insert(k.to_string(), v);
    }
    f
}

// ---------------------------------------------------------------- the fake S3

const KEY_ID: &str = "AKIDEXAMPLE";
const SECRET: &str = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY";

fn s3_store(addr: &str) -> StoreConfig {
    set_secret("TEST_S3_SECRET", SECRET);
    StoreConfig { name: "minio".into(), kind: "s3".into(), endpoint: format!("http://{addr}"), access_key_id: KEY_ID.into(), secret_key_env: "TEST_S3_SECRET".into(), ..Default::default() }
}

/// A MinIO-like server, path style, with one bucket `media` holding `files()`: pages of two.
fn fake_s3() -> (StoreConfig, Arc<Mutex<Vec<Seen>>>) {
    let objects = files();
    let store = Arc::new(Mutex::new(None::<StoreConfig>));
    let st = store.clone();
    let (addr, seen) = serve(move |s| {
        let cfg = st.lock().unwrap().clone().unwrap();
        // The signature, made again here from what was sent, must be the one sent.
        let d = &s.headers["x-amz-date"];
        let at: jiff::Timestamp = format!("{}-{}-{}T{}:{}:{}Z", &d[..4], &d[4..6], &d[6..8], &d[9..11], &d[11..13], &d[13..15]).parse().unwrap();
        let c = S3::of(&cfg).unwrap();
        assert_eq!(s.headers["host"], c.endpoint.host);
        let again = c.sign(&c.endpoint, &s.path, &s.query, s.headers.get("range").map(String::as_str), at);
        let auth = again.headers.iter().find(|(k, _)| k == "authorization").unwrap();
        if s.headers.get("authorization") != Some(&auth.1) {
            return error(403, "SignatureDoesNotMatch");
        }
        let path = decode(&s.path);
        if path == "/" {
            return xml("<ListAllMyBucketsResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><Buckets><Bucket><Name>media</Name><CreationDate>2024-01-02T03:04:05.000Z</CreationDate></Bucket><Bucket><Name>logs</Name><CreationDate>2024-01-02T03:04:05.000Z</CreationDate></Bucket></Buckets></ListAllMyBucketsResult>".into());
        }
        let (bucket, key) = path[1..].split_once('/').unwrap_or((&path[1..], ""));
        if bucket != "media" {
            return error(404, "NoSuchBucket");
        }
        if key.is_empty() && s.param("list-type").as_deref() == Some("2") {
            let prefix = s.param("prefix").unwrap_or_default();
            let all = group(&objects, &prefix, s.param("delimiter").as_deref());
            let from: usize = s.param("continuation-token").map_or(0, |t| t.parse().unwrap());
            let page = &all[from..(from + 2).min(all.len())];
            // Asked for, keys come URL-encoded, a space as `+` (as Amazon sends them).
            let url = s.param("encoding-type").as_deref() == Some("url");
            let name = |k: &str| if url { encode(k, true).replace("%20", "+") } else { quick_xml::escape::escape(k).into_owned() };
            let mut body = String::from(if url { "<ListBucketResult><EncodingType>url</EncodingType>" } else { "<ListBucketResult>" });
            for (k, v) in page {
                match v {
                    None => body += &format!("<CommonPrefixes><Prefix>{}</Prefix></CommonPrefixes>", name(k)),
                    Some(v) => body += &format!("<Contents><Key>{}</Key><LastModified>2024-05-06T07:08:09.000Z</LastModified><Size>{}</Size></Contents>", name(k), v.len()),
                }
            }
            let more = from + 2 < all.len();
            body += &format!("<IsTruncated>{more}</IsTruncated>");
            if more {
                body += &format!("<NextContinuationToken>{}</NextContinuationToken>", from + 2);
            }
            return xml(body + "</ListBucketResult>");
        }
        match objects.get(key) {
            _ if key == "odd416" => error(416, "InvalidRange"),
            Some(bytes) => object(bytes, s.headers.get("range")),
            None => error(404, "NoSuchKey"),
        }
    });
    let cfg = s3_store(&addr);
    *store.lock().unwrap() = Some(cfg.clone());
    (cfg, seen)
}

fn root() -> PathBuf {
    std::env::temp_dir().join("coxswain-storage-tests-root-not-made").join(MARKER)
}

fn names(entries: &[Entry]) -> Vec<String> {
    entries.iter().map(|e| if e.is_dir { format!("{}/", e.name) } else { e.name.clone() }).collect()
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("coxswain-storage-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn signature_version_4_is_amazons_own_example() {
    // The examples in Amazon's Signature Version 4 documentation for S3: GET Object with a
    // range, and a listing, in the bucket's own host name.
    let c = S3 { endpoint: Endpoint::parse("https://s3.amazonaws.com"), region: "us-east-1".into(), path_style: false, key_id: "AKIAIOSFODNN7EXAMPLE".into(), secret: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into(), token: None };
    let at: jiff::Timestamp = "2013-05-24T00:00:00Z".parse().unwrap();
    let r = c.object("examplebucket", "test.txt", Some("bytes=0-9"), at);
    assert_eq!(r.url, "https://examplebucket.s3.amazonaws.com/test.txt");
    let auth = &r.headers.iter().find(|(k, _)| k == "authorization").unwrap().1;
    assert_eq!(auth, "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41");
    let (ep, path) = c.place("examplebucket", "");
    let r = c.sign(&ep, &path, &query(&[("prefix", "J"), ("max-keys", "2")]), None, at);
    assert!(r.headers.iter().any(|(k, v)| k == "authorization" && v.ends_with("Signature=34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7")), "{r:?}");
}

#[test]
fn an_s3_store_is_browsed_as_folders() {
    let (store, seen) = fake_s3();
    let cfg = StorageConfig { preview_mb: 1, stores: vec![store] };
    let root = root();
    assert_eq!(names(&list_in(&cfg, &root, &root).unwrap()), ["../", "minio/"]);
    assert_eq!(names(&list_in(&cfg, &root, &root.join("minio")).unwrap()), ["../", "media/", "logs/"]);
    let top = list_in(&cfg, &root, &root.join("minio/media")).unwrap();
    // Every page of two read; `..` and the odd keys (`docs/../evil.txt`, `docs//twice.txt`) left
    // out, the folder's own marker `docs/` too.
    // `both` is a folder and a file; `hns`, empty, only marks its folder.
    assert_eq!(names(&top), ["../", "both/", "docs/", "hns/", "photos/", "big.bin", "both", "empty.txt", "odd416", "readme.txt"]);
    assert!(seen.lock().unwrap().iter().filter(|s| s.param("list-type").is_some()).all(|s| s.param("encoding-type").as_deref() == Some("url")));
    let readme = top.iter().find(|e| e.name == "readme.txt").unwrap();
    assert_eq!((readme.size, readme.path.clone()), (6, root.join("minio/media/readme.txt")));
    assert_eq!(readme.modified, "2024-05-06T07:08:09Z".parse::<jiff::Timestamp>().unwrap().as_second() as u64);
    assert_eq!(top[0].path, root.join("minio"));
    assert_eq!(names(&list_in(&cfg, &root, &root.join("minio/media/docs")).unwrap()), ["../", "deep/", "a.md", "b.md"]);
    assert_eq!(names(&list_in(&cfg, &root, &root.join("minio/media/photos")).unwrap()), ["../", "ø 1+2.jpg"]);
    // A key of any characters is read back by its name (signed as it is sent).
    assert_eq!(read_in(&cfg, &root, &root.join("minio/media/photos/ø 1+2.jpg")).unwrap(), b"jpeg");
    assert_eq!(read_in(&cfg, &root, &root.join("minio/media/readme.txt")).unwrap(), b"hello\n");
    assert_eq!(read_in(&cfg, &root, &root.join("minio/media/empty.txt")).unwrap(), b"");
    // Past the cap: refused, not cut.
    let big = read_in(&cfg, &root, &root.join("minio/media/big.bin")).unwrap_err();
    assert_eq!(big.kind(), io::ErrorKind::FileTooLarge);
    // Nothing but GETs, each signed (a bad one would have come back 403).
    assert!(seen.lock().unwrap().iter().all(|s| s.method == "GET"));
    // The preview asked for only the first megabyte and one byte more is never read.
    assert!(seen.lock().unwrap().iter().any(|s| s.path.ends_with("/big.bin") && s.headers.get("range").map(String::as_str) == Some("bytes=0-1048575")));
}

/// What is copied from a store keeps the ACL entries its folder hands down, and a copy that is
/// stopped leaves nothing where they forbid deleting (ZFS, #2100).
#[cfg(any(target_os = "freebsd", target_os = "netbsd", target_os = "illumos", target_os = "solaris"))]
#[test]
fn what_is_copied_out_keeps_what_its_folder_hands_down() {
    let Some((_d, into)) = crate::fs::hands_down("from-a-store") else { return };
    let (store, _seen) = fake_s3();
    let cfg = StorageConfig { preview_mb: 1, stores: vec![store] };
    let root = root();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let mut left = vec![];
    for what in ["minio/media/big.bin", "minio/media/docs/deep"] {
        crate::stop::during(&stop, || copy_out_in(&cfg, &root, &root.join(what), &into)).unwrap_err();
        left.extend(std::fs::read_dir(&into).unwrap().map(|e| (what, e.unwrap().file_name())));
    }
    for what in ["minio/media/readme.txt", "minio/media/docs/deep"] {
        copy_out_in(&cfg, &root, &root.join(what), &into).unwrap();
    }
    let (all, lost) = crate::fs::lost_entries(&into);
    assert_eq!((left, all, lost), (vec![], 3, vec![]));
}

#[test]
fn objects_and_folders_are_copied_out_and_nothing_remote_changes() {
    let (store, seen) = fake_s3();
    let cfg = StorageConfig { preview_mb: 1, stores: vec![store] };
    let root = root();
    let dest = scratch("s3-copy");
    let got = copy_out_in(&cfg, &root, &root.join("minio/media/big.bin"), &dest).unwrap();
    assert_eq!((got.clone(), std::fs::metadata(&got).unwrap().len()), (dest.join("big.bin"), 3 << 20));
    // Never over a file that is there.
    assert_eq!(copy_out_in(&cfg, &root, &root.join("minio/media/big.bin"), &dest).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    // A folder with keys no file can be named after (one would climb out of it, one has an
    // empty part): refused whole, the keys counted and the first named; nothing written.
    let odd = copy_out_in(&cfg, &root, &root.join("minio/media/docs"), &dest).unwrap_err();
    assert_eq!(odd.kind(), io::ErrorKind::InvalidInput);
    assert_eq!(odd.to_string(), t!("storage.bad_keys", "n" => 2, "name" => "docs/../evil.txt"));
    // Into a folder that is not there: an error, none is made (as it always was).
    for what in ["minio/media/big.bin", "minio/media/docs/deep"] {
        let e = copy_out_in(&cfg, &root, &root.join(what), &dest.join("none/x")).unwrap_err();
        assert!(e.kind() == io::ErrorKind::NotFound && !dest.join("none").exists(), "{what}: {e}");
    }
    // One that cannot be given its name is kept, and the error names where (#2101).
    let odd = scratch("s3-copy-unnamed");
    crate::fs::REFUSES.set(Some(|_| true));
    let e = copy_out_in(&cfg, &root, &root.join("minio/media/docs/deep"), &odd).unwrap_err().to_string();
    crate::fs::REFUSES.set(None);
    let kept = std::fs::read_dir(&odd).unwrap().next().unwrap().unwrap().path();
    assert!(e.contains(&kept.display().to_string()) && std::fs::read(kept.join("deep/c.txt")).unwrap() == b"c", "{e}");
    std::fs::remove_dir_all(&odd).unwrap();
    // One whose name is taken meanwhile goes: the storage still has it.
    let taken = scratch("s3-copy-taken");
    crate::fs::MEANWHILE.set(Some(|to| {
        let _ = std::fs::create_dir(to);
    }));
    let e = copy_out_in(&cfg, &root, &root.join("minio/media/docs/deep"), &taken).unwrap_err();
    crate::fs::MEANWHILE.set(None);
    assert_eq!((e.kind(), std::fs::read_dir(&taken).unwrap().count()), (io::ErrorKind::AlreadyExists, 1), "{e}");
    std::fs::remove_dir_all(&taken).unwrap();
    let deep = copy_out_in(&cfg, &root, &root.join("minio/media/docs/deep"), &dest).unwrap();
    assert_eq!(std::fs::read(deep.join("c.txt")).unwrap(), b"c");
    // The folder `hns`, its empty marker object left out; `both`, a file and a folder at once,
    // refused.
    let hns = copy_out_in(&cfg, &root, &root.join("minio/media/hns"), &dest).unwrap();
    assert!(hns.is_dir() && std::fs::read(hns.join("y.txt")).unwrap() == b"y");
    assert_eq!(copy_out_in(&cfg, &root, &root.join("minio/media/both"), &dest).unwrap_err().to_string(), t!("storage.clash", "name" => "both"));
    // Only a ranged request's 416 means an empty object: a whole one's is an error.
    assert!(copy_out_in(&cfg, &root, &root.join("minio/media/odd416"), &dest).is_err());
    let mut left: Vec<_> = std::fs::read_dir(&dest).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    left.sort();
    assert_eq!(left, ["big.bin", "deep", "hns"], "no passing names left");
    // Once whole, with the permissions a new file and folder get here (its owner's only while
    // it was written).
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        let probe = scratch("s3-copy-probe");
        std::fs::write(probe.join("f"), b"").unwrap();
        std::fs::create_dir(probe.join("d")).unwrap();
        assert_eq!((mode(&dest.join("big.bin")), mode(&deep), mode(&deep.join("c.txt"))), (mode(&probe.join("f")), mode(&probe.join("d")), mode(&probe.join("f"))));
        std::fs::remove_dir_all(&probe).unwrap();
    }
    // Under another name, as F5 to a path does.
    copy_out_in(&cfg, &root, &root.join("minio/media/readme.txt"), &dest.join("notes.txt")).unwrap();
    assert_eq!(std::fs::read(dest.join("notes.txt")).unwrap(), b"hello\n");
    // A store's list of buckets is not copied whole.
    assert_eq!(copy_out_in(&cfg, &root, &root.join("minio"), &dest).unwrap_err().kind(), io::ErrorKind::Unsupported);
    let missing = copy_out_in(&cfg, &root, &root.join("minio/media/nothing"), &dest).unwrap_err();
    assert_eq!(missing.kind(), io::ErrorKind::NotFound);
    assert!(!dest.join("nothing").exists());
    assert!(seen.lock().unwrap().iter().all(|s| s.method == "GET"));
    std::fs::remove_dir_all(&dest).unwrap();
}

#[test]
fn a_wrong_secret_says_what_the_store_said() {
    let (mut store, _) = fake_s3();
    set_secret("TEST_S3_WRONG", "not the secret");
    store.secret_key_env = "TEST_S3_WRONG".into();
    let cfg = StorageConfig { preview_mb: 1, stores: vec![store] };
    let e = list_in(&cfg, &root(), &root().join("minio")).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
    assert!(e.to_string().contains("SignatureDoesNotMatch"), "{e}");
}

#[test]
fn a_missing_variable_is_named() {
    let store = StoreConfig { name: "aws".into(), kind: "s3".into(), access_key_id: "AKID".into(), secret_key_env: "COXSWAIN_TEST_UNSET_VARIABLE".into(), ..Default::default() };
    let e = Client::of(&store).err().unwrap();
    assert!(e.to_string().contains("COXSWAIN_TEST_UNSET_VARIABLE"), "{e}");
    let shown = shown(&StorageConfig { preview_mb: 1, stores: vec![store] });
    assert_eq!(shown[0].host, "https://s3.us-east-1.amazonaws.com");
    assert!(shown[0].problem.as_ref().is_some_and(|p| p.contains("COXSWAIN_TEST_UNSET_VARIABLE")));
    let odd = StoreConfig { name: "x".into(), kind: "ftp".into(), ..Default::default() };
    assert!(Client::of(&odd).is_err());
}

#[test]
fn paths_in_the_stores() {
    let root = root();
    assert_eq!(split_in(&root, &root), Some(At::default()));
    assert_eq!(split_in(&root, &root.join("a/b/c/d.txt")), Some(At { store: "a".into(), bucket: "b".into(), key: "c/d.txt".into() }));
    assert_eq!(split_in(&root, &root.parent().unwrap().join("other")), None);
    let at = At { store: "a".into(), bucket: "b".into(), key: "c/d.txt".into() };
    assert_eq!(path_in(&root, &at), root.join("a").join("b").join("c").join("d.txt"));
    // A real folder of that name hides the place.
    let real = scratch("real").join(MARKER);
    std::fs::create_dir(&real).unwrap();
    assert_eq!(split_in(&real, &real.join("a")), None);
    std::fs::remove_dir_all(real.parent().unwrap()).unwrap();
}

#[test]
fn endpoints_and_regions() {
    assert_eq!(Endpoint::parse("https://minio.example:443/"), Endpoint { scheme: "https".into(), host: "minio.example".into(), path: String::new() });
    assert_eq!(Endpoint::parse("http://127.0.0.1:9000/s3/"), Endpoint { scheme: "http".into(), host: "127.0.0.1:9000".into(), path: "/s3".into() });
    let aws = StoreConfig { region: "eu-central-1".into(), ..Default::default() };
    assert_eq!(s3_endpoint(&aws).host, "s3.eu-central-1.amazonaws.com");
    assert_eq!(encode("a b/ø+~", true), "a%20b/%C3%B8%2B~");
    assert_eq!(query(&[("prefix", "a b/"), ("delimiter", "/")]), "delimiter=%2F&prefix=a%20b%2F");
}

// ---------------------------------------------------------------- the fake Azure

#[test]
fn a_signature_in_a_url_never_reaches_an_error() {
    assert_eq!(redact("http://h/c?sv=1&sig=SECRET failed (x)"), "http://h/c?… failed (x)");
    // A server that cannot be reached, asked with a SAS: its error names no signature.
    let gone = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = gone.local_addr().unwrap();
    drop(gone);
    let e = get(&Req { url: format!("http://{addr}/c?comp=list&sig=SECRET"), headers: vec![] }).err().unwrap();
    assert!(!e.to_string().contains("SECRET"), "{e}");
}

#[test]
fn connection_strings() {
    let dev = parse_conn("UseDevelopmentStorage=true").unwrap();
    assert_eq!((dev.account.as_str(), dev.blob.as_str()), (AZURITE_ACCOUNT, "http://127.0.0.1:10000/devstoreaccount1"));
    let c = parse_conn("DefaultEndpointsProtocol=https;AccountName=acme;AccountKey=a2V5;EndpointSuffix=core.windows.net").unwrap();
    assert_eq!((c.account.as_str(), c.key.as_deref(), c.blob.as_str()), ("acme", Some(&b"key"[..]), "https://acme.blob.core.windows.net"));
    let sas = parse_conn("BlobEndpoint=https://acme.blob.core.windows.net/;SharedAccessSignature=?sv=2022-11-02&sig=abc%3D").unwrap();
    assert_eq!((sas.account.as_str(), sas.sas.as_deref(), sas.key), ("acme", Some("sv=2022-11-02&sig=abc%3D"), None));
    assert!(parse_conn("AccountName=acme").is_none(), "neither a key nor a signature");
    assert!(parse_conn("AccountName=acme;AccountKey=not base64!").is_none());
}

/// An Azurite-like server: account in the path, container `logs` holding `files()`, pages of
/// two; with `sas` it takes that signature in the query instead of a Shared Key.
fn fake_azure(sas: bool) -> (StoreConfig, Arc<Mutex<Vec<Seen>>>) {
    let objects = files();
    let conn = Arc::new(Mutex::new(None::<Conn>));
    let cn = conn.clone();
    let (addr, seen) = serve(move |s| {
        let conn = cn.lock().unwrap().clone().unwrap();
        let az = Azure { conn: conn.clone() };
        if sas {
            if s.param("sig").as_deref() != Some("secret=") || s.headers.contains_key("authorization") {
                return error(403, "AuthenticationFailed");
            }
        } else {
            let at = jiff::fmt::rfc2822::DateTimeParser::new().parse_timestamp(&s.headers["x-ms-date"]).unwrap();
            let ep = Endpoint::parse(&conn.blob);
            let path = s.path.strip_prefix(&ep.path).unwrap();
            let params: Vec<(String, String)> = s.query.split('&').filter_map(|p| p.split_once('=')).map(|(k, v)| (decode(k), decode(v))).collect();
            let params: Vec<(&str, &str)> = params.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            let again = az.sign(path, &params, s.headers.get("x-ms-range").map(String::as_str), at);
            let auth = again.headers.iter().find(|(k, _)| k == "authorization").unwrap();
            if s.headers.get("authorization") != Some(&auth.1) || s.headers.get("x-ms-version").map(String::as_str) != Some(AZURE_VERSION) {
                return error(403, "AuthenticationFailed");
            }
        }
        let path = decode(&s.path);
        let rest = path.strip_prefix(&format!("/{AZURITE_ACCOUNT}/")).unwrap_or("");
        let page = |all: &[String], marker: Option<String>| {
            let from: usize = marker.map_or(0, |m| m.parse().unwrap());
            let next = if from + 2 < all.len() { (from + 2).to_string() } else { String::new() };
            (all[from..(from + 2).min(all.len())].join(""), next)
        };
        if rest.is_empty() && s.param("comp").as_deref() == Some("list") {
            let all: Vec<String> = ["logs", "media", "pics"].iter().map(|c| format!("<Container><Name>{c}</Name><Properties><Last-Modified>Wed, 09 Sep 2009 09:20:02 GMT</Last-Modified></Properties></Container>")).collect();
            let (items, next) = page(&all, s.param("marker"));
            return xml(format!("<?xml version=\"1.0\" encoding=\"utf-8\"?><EnumerationResults><Containers>{items}</Containers><NextMarker>{next}</NextMarker></EnumerationResults>"));
        }
        let (container, name) = rest.split_once('/').unwrap_or((rest, ""));
        if container != "logs" {
            return error(404, "ContainerNotFound");
        }
        if name.is_empty() && s.param("restype").as_deref() == Some("container") {
            let prefix = s.param("prefix").unwrap_or_default();
            let all: Vec<String> = group(&objects, &prefix, s.param("delimiter").as_deref())
                .into_iter()
                .map(|(k, v)| match v {
                    None => format!("<BlobPrefix><Name>{k}</Name></BlobPrefix>"),
                    Some(v) => format!("<Blob><Name>{}</Name><Properties><Last-Modified>Wed, 09 Sep 2009 09:20:02 GMT</Last-Modified><Content-Length>{}</Content-Length></Properties></Blob>", quick_xml::escape::escape(k.as_str()), v.len()),
                })
                .collect();
            let (items, next) = page(&all, s.param("marker"));
            return xml(format!("<EnumerationResults ContainerName=\"logs\"><Blobs>{items}</Blobs><NextMarker>{next}</NextMarker></EnumerationResults>"));
        }
        match objects.get(name) {
            _ if name == "odd416" => error(416, "InvalidRange"),
            Some(bytes) => object(bytes, s.headers.get("x-ms-range")),
            None => error(404, "BlobNotFound"),
        }
    });
    let text = if sas {
        format!("BlobEndpoint=http://{addr}/{AZURITE_ACCOUNT};SharedAccessSignature=sv=2022-11-02&sig=secret%3D")
    } else {
        format!("DefaultEndpointsProtocol=http;AccountName={AZURITE_ACCOUNT};AccountKey={AZURITE_KEY};BlobEndpoint=http://{addr}/{AZURITE_ACCOUNT};")
    };
    let var = if sas { "TEST_AZURE_SAS" } else { "TEST_AZURE_KEY" };
    set_secret(var, &text);
    *conn.lock().unwrap() = parse_conn(&text);
    (StoreConfig { name: "azurite".into(), kind: "azure".into(), connection_string_env: var.into(), ..Default::default() }, seen)
}

#[test]
fn an_azure_account_is_browsed_and_copied_from() {
    for sas in [false, true] {
        let (store, seen) = fake_azure(sas);
        let cfg = StorageConfig { preview_mb: 1, stores: vec![store] };
        let root = root();
        assert_eq!(names(&list_in(&cfg, &root, &root.join("azurite")).unwrap()), ["../", "logs/", "media/", "pics/"]);
        let top = list_in(&cfg, &root, &root.join("azurite/logs")).unwrap();
        assert_eq!(names(&top), ["../", "both/", "docs/", "hns/", "photos/", "big.bin", "both", "empty.txt", "odd416", "readme.txt"]);
        assert_eq!(top.iter().find(|e| e.name == "readme.txt").unwrap().modified, 1252488002);
        assert_eq!(read_in(&cfg, &root, &root.join("azurite/logs/photos/ø 1+2.jpg")).unwrap(), b"jpeg");
        assert_eq!(read_in(&cfg, &root, &root.join("azurite/logs/empty.txt")).unwrap(), b"");
        assert_eq!(read_in(&cfg, &root, &root.join("azurite/logs/big.bin")).unwrap_err().kind(), io::ErrorKind::FileTooLarge);
        let dest = scratch(&format!("azure-copy-{sas}"));
        let deep = copy_out_in(&cfg, &root, &root.join("azurite/logs/docs/deep"), &dest).unwrap();
        assert_eq!(std::fs::read(deep.join("c.txt")).unwrap(), b"c");
        assert!(copy_out_in(&cfg, &root, &root.join("azurite/logs/docs"), &dest).is_err(), "odd keys in it");
        let hns = copy_out_in(&cfg, &root, &root.join("azurite/logs/hns"), &dest).unwrap();
        assert_eq!(std::fs::read(hns.join("y.txt")).unwrap(), b"y");
        assert!(!dest.join("evil.txt").exists() && !dest.join("docs").exists());
        assert!(seen.lock().unwrap().iter().all(|s| s.method == "GET"));
        std::fs::remove_dir_all(&dest).unwrap();
    }
}

#[test]
fn the_xml_reader_takes_what_the_stores_send_and_no_dtd() {
    let x = Xml::parse("<?xml version=\"1.0\"?><a xmlns=\"x\"><b>1 &amp; 2</b><c/><d><b>&#65;</b></d></a>").unwrap();
    assert_eq!(x.all("b").map(|b| b.text.as_str()).collect::<Vec<_>>(), ["1 & 2", "A"]);
    assert!(Xml::parse("<!DOCTYPE a [<!ENTITY e \"x\">]><a>&e;</a>").is_none());
}

#[test]
fn a_deeply_nested_answer_is_refused_not_a_crash() {
    let deep = format!("{}{}", "<a>".repeat(100_000), "</a>".repeat(100_000));
    assert!(Xml::parse(&deep).is_none());
    let ok = format!("{}{}", "<a>".repeat(MAX_XML_DEPTH), "</a>".repeat(MAX_XML_DEPTH));
    assert!(Xml::parse(&ok).is_some());
    // As a listing's answer: the error the user sees.
    let (addr, _) = serve(move |_| xml(format!("{}{}", "<a>".repeat(100_000), "</a>".repeat(100_000))));
    let e = get_xml(&Req { url: format!("http://{addr}/"), headers: vec![] }).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::InvalidData);
}

#[test]
fn the_action_menu_offers_only_what_reads() {
    use crate::config::Action;
    use crate::menu::{Place, Subject};
    let s = Subject { files: 1, one: true, place: Place::Storage, ..Default::default() };
    for a in [Action::Move, Action::Delete, Action::Rename, Action::NewFolder, Action::Edit, Action::Pack] {
        assert!(!a.applies(&s), "{a:?}");
    }
    assert!(Action::Copy.applies(&s) && Action::View.applies(&s));
    // A path in cloud storage takes nothing in: copying into it is refused as read-only.
    let dir = path().unwrap().join("minio/media");
    let src = scratch("into");
    std::fs::write(src.join("a.txt"), b"a").unwrap();
    let e = crate::fs::copy(&src.join("a.txt"), &dir).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(crate::fs::delete(&dir.join("readme.txt")).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    std::fs::remove_dir_all(&src).unwrap();
}

// ---------------------------------------------------------------- copies that must not go wrong

/// A server whose listings never end: each page one object and a new marker.
fn endless() -> (StoreConfig, Arc<Mutex<Vec<Seen>>>) {
    let (addr, seen) = serve(|s| {
        if s.param("list-type").is_some() {
            let n: usize = s.param("continuation-token").map_or(0, |t| t.parse().unwrap());
            return xml(format!("<ListBucketResult><Contents><Key>all/{n}.txt</Key><Size>1</Size></Contents><IsTruncated>true</IsTruncated><NextContinuationToken>{}</NextContinuationToken></ListBucketResult>", n + 1));
        }
        (200, vec![], b"x".to_vec())
    });
    (s3_store(&addr), seen)
}

#[test]
fn a_listing_without_end_stops_and_its_folder_is_not_copied_in_part() {
    let (store, seen) = endless();
    let cfg = StorageConfig { preview_mb: 1, stores: vec![store] };
    let root = root();
    let dest = scratch("endless");
    let e = copy_out_in(&cfg, &root, &root.join("minio/media/all"), &dest).unwrap_err();
    assert_eq!(e.to_string(), t!("storage.too_many", "name" => "all", "n" => MAX_ENTRIES));
    // Stopped at the page cap, and nothing fetched or written.
    assert_eq!(seen.lock().unwrap().len(), MAX_PAGES);
    assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 0);
    // Browsing it shows what came, cut there, and the apps can say so.
    assert_eq!(list_in(&cfg, &root, &root.join("minio/media/all")).unwrap().len(), 1 + MAX_PAGES);
    assert_eq!(cut(&root.join("minio/media/all")), Some(t!("storage.listing_cut", "n" => MAX_ENTRIES)));
    std::fs::remove_dir_all(&dest).unwrap();
    assert_eq!(next_page(MAX_ENTRIES, 1, "next", "").unwrap(), (false, true));
    assert_eq!(next_page(10, 1, "", "").unwrap(), (false, false));
    assert_eq!(next_page(10, 1, "same", "same").unwrap(), (false, false));
}

#[test]
fn a_listing_too_large_to_read_is_refused() {
    let (addr, _) = serve(|_| xml(format!("<ListBucketResult>{}</ListBucketResult>", "<Contents><Key>k</Key></Contents>".repeat((MAX_XML as usize) / 30))));
    let cfg = StorageConfig { preview_mb: 1, stores: vec![s3_store(&addr)] };
    let e = list_in(&cfg, &root(), &root().join("minio/media")).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::InvalidData);
}

#[test]
fn a_stopped_copy_leaves_nothing_and_a_finished_one_is_noted_for_undo() {
    let (store, _) = fake_s3();
    let cfg = StorageConfig { preview_mb: 1, stores: vec![store.clone()] };
    let root = root();
    let dest = scratch("stopped");
    // Stop at the first look, the second, …: each run leaves nothing behind, until one ends.
    let mut k = 1;
    loop {
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        crate::stop::TRIP.set(k);
        let r = crate::stop::during(&stop, || copy_out_in(&cfg, &root, &root.join("minio/media/docs/deep"), &dest));
        crate::stop::TRIP.set(0);
        match r {
            Err(e) => {
                assert!(crate::stop::is(&e), "{e}");
                assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 0, "after a stop at look {k}");
            }
            Ok(to) => {
                assert_eq!(std::fs::read(to.join("c.txt")).unwrap(), b"c");
                break;
            }
        }
        k += 1;
        assert!(k < 100, "never ended");
    }
    assert!(k > 2, "Stop was looked at between pages and objects");
    // Through the panels' copy: what it made is noted, so undo can take it back.
    configure(&StorageConfig { preview_mb: 1, stores: vec![store] });
    let mut made = None;
    let to = crate::fs::copy_locked_noting(&path().unwrap().join("minio/media/readme.txt"), &dest, None, &mut made).unwrap();
    assert_eq!((made, std::fs::read(&to).unwrap()), (Some(dest.join("readme.txt")), b"hello\n".to_vec()));
    std::fs::remove_dir_all(&dest).unwrap();
}

#[test]
fn an_object_stored_gzipped_is_copied_as_its_bytes() {
    use std::io::Write as _;
    let mut gz = flate2::write::GzEncoder::new(vec![], flate2::Compression::default());
    gz.write_all(b"<html>hello</html>").unwrap();
    let packed = gz.finish().unwrap();
    let body = packed.clone();
    let (addr, _) = serve(move |s| {
        if s.param("list-type").is_some() {
            return xml("<ListBucketResult><IsTruncated>false</IsTruncated></ListBucketResult>".into());
        }
        (200, vec![("Content-Encoding".into(), "gzip".into())], body.clone())
    });
    let cfg = StorageConfig { preview_mb: 1, stores: vec![s3_store(&addr)] };
    let root = root();
    let dest = scratch("gzip");
    let to = copy_out_in(&cfg, &root, &root.join("minio/media/page.html.gz"), &dest).unwrap();
    assert_eq!(std::fs::read(to).unwrap(), packed);
    assert_eq!(read_in(&cfg, &root, &root.join("minio/media/page.html.gz")).unwrap(), packed);
    std::fs::remove_dir_all(&dest).unwrap();
}

#[test]
fn an_answer_that_stalls_fails_and_leaves_nothing() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        let mut held = vec![];
        for conn in listener.incoming() {
            let Ok(mut c) = conn else { continue };
            let mut r = io::BufReader::new(c.try_clone().unwrap());
            let mut line = String::new();
            while r.read_line(&mut line).unwrap_or(0) > 2 {
                line.clear();
            }
            // Half the bytes it says it sends, then nothing.
            let _ = c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\n0123456789");
            held.push(c);
        }
    });
    let mut store = s3_store(&addr);
    store.path_style = Some(true);
    let dest = scratch("stall");
    // Ends at the idle limit: a read that waits for ever would hang the test here.
    let res = Client::of(&store).unwrap().get("media", "a.bin", None).unwrap();
    assert!(download(res, &dest.join("a.bin"), None).is_err());
    std::fs::remove_dir_all(&dest).unwrap();
}

/// #1842: an answer without a length, from a store that never stops sending, is read only to the
/// size its listing gave, plus one byte to tell, and refused.
#[test]
fn an_answer_without_a_length_is_held_to_the_listed_size() {
    let dest = scratch("endless-body");
    let to = dest.join("a.bin");
    let res = Got { body: Box::new(io::repeat(b'x')), total: None, length: None };
    let e = download(res, &to, Some(10)).unwrap_err();
    assert_eq!(e.to_string(), t!("storage.cut_short"));
    assert!(std::fs::metadata(&to).unwrap().len() <= 11, "no more written than the listed size and one byte");
    // As listed: kept whole.
    let ok = dest.join("b.bin");
    download(Got { body: Box::new(&b"0123456789"[..]), total: None, length: None }, &ok, Some(10)).unwrap();
    assert_eq!(std::fs::read(&ok).unwrap(), b"0123456789");
    // An object that grew since it was listed: its answer's length is what counts.
    let grown = dest.join("c.bin");
    download(Got { body: Box::new(&b"0123456789ab"[..]), total: None, length: Some(12) }, &grown, Some(10)).unwrap();
    assert_eq!(std::fs::metadata(&grown).unwrap().len(), 12);
    std::fs::remove_dir_all(&dest).unwrap();
}

/// #1842: a folder copied from a store whose object sends more than its listed size, without a
/// length: refused, and nothing is left at the destination.
#[test]
fn a_folder_with_an_object_past_its_listed_size_leaves_nothing() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        for conn in listener.incoming() {
            let Ok(mut c) = conn else { continue };
            let mut r = io::BufReader::new(c.try_clone().unwrap());
            let mut first = String::new();
            let _ = r.read_line(&mut first);
            let mut line = String::new();
            while r.read_line(&mut line).unwrap_or(0) > 2 {
                line.clear();
            }
            if first.contains("list-type=2") {
                let body = "<ListBucketResult><Contents><Key>dir/ok.txt</Key><Size>2</Size></Contents><Contents><Key>dir/z.bin</Key><Size>10</Size></Contents><IsTruncated>false</IsTruncated></ListBucketResult>";
                let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
            } else if first.contains("ok.txt") {
                let _ = c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
            } else {
                // No length: a body that runs on until the connection closes, far past 10 bytes.
                let _ = c.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
                let _ = c.write_all(&[b'x'; 1 << 16]);
            }
        }
    });
    let mut store = s3_store(&addr);
    store.path_style = Some(true);
    let cfg = StorageConfig { preview_mb: 1, stores: vec![store] };
    let root = root();
    let dest = scratch("past-listed");
    let e = copy_out_in(&cfg, &root, &root.join("minio/media/dir"), &dest).unwrap_err();
    assert_eq!(e.to_string(), t!("storage.cut_short"));
    assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 0, "nothing left");
    std::fs::remove_dir_all(&dest).unwrap();
}

/// #1842: a key from a listing with `encoding-type=url` is decoded only where two digits of
/// sixteen follow a `%`: `%+A` is no line feed.
#[test]
fn listed_keys_are_decoded_strictly() {
    assert_eq!(super::decode("a%+Ab"), "a% Ab", "a plus is a space, never part of a %XX");
    assert_eq!(super::decode("a+b%2Bc%41%4"), "a b+cA%4");
    assert_eq!(super::decode("caf%C3%A9"), "café");
}

#[test]
fn names_windows_would_take_for_a_device_or_change_are_not_used() {
    for bad in ["NUL", "con", "COM1", "aux.txt", "lpt9.log", "name.", "name ", "a:b", "a\\b"] {
        assert!(!usable_on(bad, true), "{bad}");
    }
    for fine in ["NUL", "aux.txt", "name.", "name "] {
        assert!(usable_on(fine, false), "{fine}");
    }
    for never in ["", ".", "..", "a/b", "a\0b"] {
        assert!(!usable_on(never, false) && !usable_on(never, true), "{never:?}");
    }
    assert!(usable_on("console.log", true) && usable_on("COM10", true) && usable_on("ø 1+2.jpg", true));
}

#[test]
fn a_bucket_in_the_host_name_must_fit_one() {
    let mut c = S3 { endpoint: Endpoint::parse("https://s3.amazonaws.com"), region: "us-east-1".into(), path_style: false, key_id: "AKID".into(), secret: "s".into(), token: None };
    assert!(c.check_bucket("my.bucket-1").is_ok());
    for bad in ["My_Bucket", "a", "evil.com/x", "a@b", &"x".repeat(64)] {
        assert_eq!(c.check_bucket(bad).unwrap_err().kind(), io::ErrorKind::InvalidInput, "{bad}");
    }
    c.path_style = true;
    assert!(c.check_bucket("My_Bucket").is_ok());
}

#[test]
fn secrets_stay_out_of_what_is_printed_and_shown() {
    let c = S3 { endpoint: Endpoint::parse("https://s3.amazonaws.com"), region: "us-east-1".into(), path_style: false, key_id: "AKID".into(), secret: "s".into(), token: Some("TOKEN".into()) };
    let r = c.object("bucket", "k", None, "2013-05-24T00:00:00Z".parse().unwrap());
    let printed = format!("{r:?}");
    assert!(!printed.contains("Signature=") && !printed.contains("TOKEN"), "{printed}");
    let sas = parse_conn("BlobEndpoint=https://acme.blob.core.windows.net/;SharedAccessSignature=sv=1&sig=SECRET").unwrap();
    let key = parse_conn("AccountName=acme;AccountKey=a2V5").unwrap();
    for printed in [format!("{sas:?}"), format!("{key:?}"), format!("{:?}", Azure { conn: sas }.blob("c", "b", None, "2013-05-24T00:00:00Z".parse().unwrap()))] {
        assert!(!printed.contains("SECRET") && !printed.contains("a2V5") && !printed.contains("key\": [") && !printed.contains("SharedKey acme:"), "{printed}");
    }
    // A store's own message: one line, cut short.
    let long = format!("{}\nsecond line", "m".repeat(1000));
    let (addr, _) = serve(move |_| (500, vec![], format!("<Error><Code>Odd</Code><Message>{long}</Message></Error>").into_bytes()));
    let e = get(&Req { url: format!("http://{addr}/"), headers: vec![] }).err().unwrap().to_string();
    assert!(!e.contains('\n') && e.chars().count() < MAX_MESSAGE + 100, "{e}");
    // The secret from the variable without the spaces or line end it was pasted with.
    set_secret("TEST_TRIMMED", "  s3cret\n");
    assert_eq!(secret("x", "TEST_TRIMMED").unwrap(), "s3cret");
}

#[test]
fn stores_named_oddly_or_twice_or_over_plain_http_are_noticed() {
    let mk = |name: &str, endpoint: &str| StoreConfig { name: name.into(), kind: "s3".into(), endpoint: endpoint.into(), access_key_id: "AKID".into(), secret_key_env: "TEST_S3_SECRET".into(), ..Default::default() };
    set_secret("TEST_S3_SECRET", SECRET);
    let cfg = StorageConfig { preview_mb: 1, stores: vec![mk("a/b", ""), mk("twice", "https://x"), mk("twice", "https://y"), mk("far", "http://192.0.2.1:9000"), mk("near", "http://127.0.0.1:9000"), mk("ipv6", "http://[::1]:9000")] };
    let shown = shown(&cfg);
    assert!(shown[0].problem.is_some() && shown[1].problem.is_some() && shown[2].problem.is_some());
    assert_eq!(shown.iter().map(|s| (s.plain_http, s.local)).collect::<Vec<_>>()[3..], [(true, false), (false, true), (false, true)]);
    assert_eq!(shown[3].host, "http://192.0.2.1:9000");
    // Listed once each, the odd name not at all.
    assert_eq!(names(&list_in(&cfg, &root(), &root()).unwrap()), ["../", "twice/", "far/", "near/", "ipv6/"]);
    // A preview cap past the most a preview holds is taken as that most.
    assert_eq!(preview_bytes(&StorageConfig { preview_mb: 1 << 40, stores: vec![] }), MAX_PREVIEW_MB << 20);
}

#[test]
fn folders_in_cloud_storage_are_not_compared() {
    let f = crate::compare::folders::Folders::open(&path().unwrap().join("minio/media"), &std::env::temp_dir(), crate::compare::folders::Mode::Quick);
    let found = f.found();
    assert!(found.done && found.error.as_deref() == Some(t!("storage.no_compare").as_str()));
}

#[test]
fn names_that_differ_only_in_case_are_found() {
    assert_eq!(case_clash(["A", "A/x.txt", "a/y.txt", "a"].into_iter()), Some("A"));
    assert_eq!(case_clash(["docs", "docs/a.md", "docs"].into_iter()), None);
    assert_eq!(case_clash(["Ø.txt", "ø.txt"].into_iter()), Some("Ø.txt"));
    // A whole listing is not marked cut.
    let (store, _) = fake_s3();
    let cfg = StorageConfig { preview_mb: 1, stores: vec![store] };
    list_in(&cfg, &root(), &root().join("minio/media")).unwrap();
    assert_eq!(cut(&root().join("minio/media")), None);
}
