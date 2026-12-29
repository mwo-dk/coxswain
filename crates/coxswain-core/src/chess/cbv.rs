//! ChessBase archives (`.cbv`): a database packed into one file, opened as the database it holds
//! (docs/previews/chess.md#chessbase-databases). The files the games need (`.cbh`, `.cbg`,
//! `.cba`, `.cbp`, `.cbt`, `.cbj`) are unpacked into this run's own folder in the cache, once
//! per archive as it is, and read from there; the archive is never changed. The unpacking is
//! bragd-gamefiles' (`bragd_gamefiles::chess::cbv`), which weighs an archive before a byte is
//! written; here the disk must have room for it too.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// What the disk must keep free after an archive is unpacked.
const SPARE: u64 = 1 << 30;
/// How many unpacked archives stay in the cache at a time.
const KEPT: usize = 4;

/// Whether `path` is a ChessBase archive, by its name.
pub fn is_cbv(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("cbv"))
}

/// The archives a `Library` reads now, once per reader: their unpacking is never evicted.
static IN_USE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// An archive in use for as long as this lives (`hold`).
pub(crate) struct Held(PathBuf);

/// Marks `cbv` in use until the `Held` is dropped: its unpacked files are kept meanwhile.
pub(crate) fn hold(cbv: &Path) -> Held {
    IN_USE.lock().unwrap_or_else(|e| e.into_inner()).push(cbv.to_path_buf());
    Held(cbv.to_path_buf())
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut in_use = IN_USE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = in_use.iter().position(|p| *p == self.0) {
            in_use.swap_remove(i);
        }
    }
}

/// Tells other runs' sweeps (`archive::sweep`, a day unchanged) that this run's folder is in use.
fn touch(run: &Path) {
    let _ = File::open(run).and_then(|f| f.set_modified(std::time::SystemTime::now()));
}

/// Archives unpacked in this run: by path, size and time, the `.cbh` files in the cache.
type Unpacked = (PathBuf, u64, Option<std::time::SystemTime>, Vec<PathBuf>);
static UNPACKED: Mutex<Vec<Unpacked>> = Mutex::new(Vec::new());

/// The `.cbh` files (or, for an archive of PGN databases, the `.pgn` files) of the databases archive `cbv` holds, in the archive's order, unpacked into
/// this run's folder in the cache (with the files beside each its games need) when they are not
/// there yet as the archive is now. Pictures and the rest are left.
pub fn unpacked(cbv: &Path) -> io::Result<Vec<PathBuf>> {
    unpacked_with(cbv, &|| false, &|_, _| {})
}

/// `unpacked`, asking `stop` between blocks and telling `progress` the packed bytes read of all.
pub(crate) fn unpacked_with(cbv: &Path, stop: &dyn Fn() -> bool, progress: &dyn Fn(u64, u64)) -> io::Result<Vec<PathBuf>> {
    let meta = std::fs::metadata(cbv)?;
    let (size, time) = (meta.len(), meta.modified().ok());
    let current = |done: &[Unpacked]| done.iter().find(|d| d.0 == cbv && d.1 == size && d.2 == time && d.3.iter().all(|p| p.is_file())).map(|d| d.3.clone());
    // The lock is held only to look and to note: other archives open while this one unpacks.
    if let Some(out) = current(&UNPACKED.lock().unwrap_or_else(|e| e.into_inner())) {
        if let Some(run) = out.first().and_then(|p| p.parent()).and_then(Path::parent) {
            touch(run);
        }
        return Ok(out);
    }
    let mut f = File::open(cbv)?;
    let plan = bragd_gamefiles::chess::cbv::plan(&mut f)?;
    let run = crate::archive::run_folder("cbv", false)?;
    let dir = run.join(format!("{:016x}", {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (cbv, size, time).hash(&mut h);
        h.finish()
    }));
    let total: u64 = plan.members.iter().map(|(_, m)| m.size).sum();
    if crate::fs::free_space(&run).is_some_and(|free| free < total.saturating_add(SPARE)) {
        return Err(io::Error::new(io::ErrorKind::StorageFull, "not enough free space in the cache to unpack the archive"));
    }
    // Unpacked into a folder of its own first, so two opens of the same archive never write
    // into one folder, and a folder in the list is always whole.
    static PART: AtomicU64 = AtomicU64::new(0);
    let part = run.join(format!("part-{}", PART.fetch_add(1, Ordering::Relaxed)));
    crate::fs::private_dir(&part)?;
    let mut read = 0u64;
    let written = plan.members.iter().try_for_each(|(name, m)| {
        let to = File::create(part.join(name))?;
        bragd_gamefiles::chess::cbv::unpack(&mut f, m, to, stop, &mut |n| progress(read + n, plan.packed))?;
        read += m.packed;
        Ok(())
    });
    if let Err(e) = written {
        let _ = std::fs::remove_dir_all(&part);
        return Err(e);
    }
    let mut done = UNPACKED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(out) = current(&done) {
        let _ = std::fs::remove_dir_all(&part);
        return Ok(out);
    }
    let _ = std::fs::remove_dir_all(&dir);
    // A virus scanner may still read what was just written.
    if let Err(e) = crate::archive::put_in_place(&part, &dir) {
        let _ = std::fs::remove_dir_all(&part);
        return Err(e);
    }
    // This archive's older unpacking goes, then the oldest not in use past the four last kept
    // (the search store reading many archives keeps no more than that in the cache). When all
    // are in use, there are more for a while.
    let mut gone: Vec<Unpacked> = vec![];
    done.retain(|d| d.0 != cbv || {
        gone.push(d.clone());
        false
    });
    let in_use = IN_USE.lock().unwrap_or_else(|e| e.into_inner());
    while done.len() >= KEPT {
        let Some(i) = done.iter().position(|d| !in_use.contains(&d.0)) else { break };
        gone.push(done.remove(i));
    }
    drop(in_use);
    for old in gone {
        if let Some(d) = old.3.first().and_then(|p| p.parent())
            && d != dir
        {
            let _ = std::fs::remove_dir_all(d);
        }
    }
    let out: Vec<PathBuf> = (0..plan.databases).map(|n| dir.join(format!("db{n}.{}", plan.ending))).collect();
    done.push((cbv.to_path_buf(), size, time, out.clone()));
    touch(&run);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An archive whose one member claims 4 GB from 65 KB, and one whose three members together
    /// claim far past what their packed bytes can hold: refused, nothing left behind.
    #[test]
    fn a_bomb_is_refused() {
        let block = [&(65_000u16).to_le_bytes()[..], &[0, 0, 0], &[0u8; 64_996][..]].concat();
        let d = std::env::temp_dir().join(format!("coxswain-cbv-bomb-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let rec = 140usize;
        let mut file = vec![8u8, 0, 1, 0, rec as u8, 0, 3, 0];
        let mut r = vec![0u8; rec];
        r[..9].copy_from_slice(b"Games.cbh");
        r[132..136].copy_from_slice(&(block.len() as u32).to_le_bytes());
        r[136..140].copy_from_slice(&u32::MAX.to_le_bytes());
        file.extend(r);
        file.extend(&block);
        let cbv = d.join("Bomb.cbv");
        std::fs::write(&cbv, &file).unwrap();
        assert!(unpacked(&cbv).unwrap_err().to_string().contains("far larger"));
        let mut file = vec![8u8, 0, 3, 0, rec as u8, 0, 3, 0];
        for (i, name) in ["Games.cbh", "Games.cbg", "Games.cba"].iter().enumerate() {
            let mut r = vec![0u8; rec];
            r[..9].copy_from_slice(name.as_bytes());
            r[128..132].copy_from_slice(&((8 + 3 * rec + i * block.len()) as u32).to_le_bytes());
            r[132..136].copy_from_slice(&(block.len() as u32).to_le_bytes());
            r[136..140].copy_from_slice(&(60u32 << 20).to_le_bytes());
            file.extend(r);
        }
        file.extend(block.repeat(3));
        let cbv = d.join("Three.cbv");
        std::fs::write(&cbv, &file).unwrap();
        let e = unpacked(&cbv).unwrap_err().to_string();
        assert!(e.contains("larger unpacked"), "{e}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The tests that unpack archives take `archive`'s lock: the archives kept (`KEPT`) are
    /// counted over all of them, and `archive::clean_up` (in tests that hold it) empties this
    /// run's `cbv` folder, so none may run beside another.
    fn unpacking() -> crate::archive::tests::Alone {
        crate::archive::tests::nested_alone()
    }

    /// What unpacks `.cbv` archives and what empties their folder (`archive::clean_up`, in the
    /// archive tests) wait for one another: one lock.
    #[test]
    fn unpacking_and_the_archive_clean_up_share_one_lock() {
        let got = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mine = unpacking();
        let t = {
            let got = got.clone();
            std::thread::spawn(move || {
                let _alone = crate::archive::tests::nested_alone();
                got.store(true, std::sync::atomic::Ordering::SeqCst);
            })
        };
        for _ in 0..10_000 {
            std::thread::yield_now();
        }
        assert!(!got.load(std::sync::atomic::Ordering::SeqCst), "taken while unpacking holds it");
        drop(mine);
        t.join().unwrap();
        assert!(got.load(std::sync::atomic::Ordering::SeqCst));
    }

    /// The ChessBase test database (`cbh-test/Games.*`).
    fn test_base() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/chess/cbh-test/Games.cbh")
    }

    /// An archive of `files` (name, bytes), each in stored blocks of 1000 bytes.
    fn archive(files: &[(String, Vec<u8>)]) -> Vec<u8> {
        let rec = 173usize;
        let mut out = vec![8u8, 0, files.len() as u8, 0, rec as u8, 0, 3, 0];
        let streams: Vec<Vec<u8>> = files
            .iter()
            .map(|(_, b)| {
                let mut s = vec![];
                for c in b.chunks(1000) {
                    s.extend(((c.len() + 1) as u16).to_le_bytes());
                    s.extend([0, 0, 0]);
                    s.extend(c);
                }
                s
            })
            .collect();
        let mut at = 8 + files.len() * rec;
        for ((name, b), st) in files.iter().zip(&streams) {
            let mut r = vec![0u8; rec];
            r[..name.len()].copy_from_slice(name.as_bytes());
            r[128..132].copy_from_slice(&(at as u32).to_le_bytes());
            r[132..136].copy_from_slice(&(st.len() as u32).to_le_bytes());
            r[136..140].copy_from_slice(&(b.len() as u32).to_le_bytes());
            out.extend(r);
            at += st.len();
        }
        out.extend(streams.concat());
        out
    }

    /// An archive of two databases lists the games of both, the second's after the first's,
    /// and each opens from its own files.
    #[test]
    fn every_database_of_an_archive_is_read() {
        let _one = unpacking();
        let d = std::env::temp_dir().join(format!("coxswain-cbv-two-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let mut files: Vec<(String, Vec<u8>)> = vec![];
        for name in ["Games", "More"] {
            for ext in ["cbh", "cbg", "cba", "cbp", "cbt"] {
                files.push((format!("{name}.{ext}"), std::fs::read(test_base().with_extension(ext)).unwrap()));
            }
        }
        let cbv = d.join("Two.cbv");
        std::fs::write(&cbv, archive(&files)).unwrap();
        assert_eq!(unpacked(&cbv).unwrap().len(), 2);
        let lib = super::super::Library::open(&cbv).unwrap();
        while !lib.progress().done {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(lib.progress().games, 2);
        // The second game is the second database's: its record names it above.
        assert_eq!((lib.rec(0).unwrap().offset >> 32, lib.rec(1).unwrap().offset >> 32), (0, 1));
        assert_eq!(lib.game(1).unwrap().main_line().len(), 5);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// An archive of a PGN database (ChessBase backs those up as `.cbv` too: the `.pgn`, its
    /// `.ini` and `.pgi`) opens as the PGN file: the table, a game, its positions, Find's line.
    #[test]
    fn an_archive_of_a_pgn_database_opens_as_it() {
        let _one = unpacking();
        let d = std::env::temp_dir().join(format!("coxswain-cbv-pgn-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let pgn = "[White \"Morphy, Paul\"]\n[Black \"Anderssen, Adolf\"]\n[Result \"1-0\"]\n\n1. e4 e5 2. Nf3 Nc6 3. Bb5 1-0\n\n[White \"Tal, Mikhail\"]\n[Black \"Botvinnik, Mikhail\"]\n[Result \"0-1\"]\n\n1. d4 Nf6 0-1\n";
        let files: Vec<(String, Vec<u8>)> =
            vec![("Games.pgn".into(), pgn.into()), ("Games.ini".into(), b"[x]".to_vec()), ("Games.pgi".into(), vec![0; 40])];
        let cbv = d.join("Games.cbv");
        std::fs::write(&cbv, archive(&files)).unwrap();
        let lib = super::super::Library::open(&cbv).unwrap();
        while !lib.progress().done {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(lib.progress().error, None);
        assert_eq!(lib.progress().games, 2);
        assert_eq!(lib.row(1).unwrap().white, "Tal, Mikhail");
        assert_eq!(lib.game(0).unwrap().main_line().len(), 5);
        assert_eq!(lib.game(1).unwrap().main_line().len(), 2);
        assert!(super::super::games::search_text(&cbv, 1 << 20).unwrap().contains("Botvinnik, Mikhail"));
        let mut seen = vec![];
        super::super::games::positions(&cbv, &|| false, |n, keys| seen.push((n, keys.len()))).unwrap();
        assert_eq!(seen, [(0, 5), (1, 2)]);
        drop(lib);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A database packed into an archive (stored blocks, a picture in a folder of its own beside
    /// it) opens as the database: the table, a game, Find's line; the archive is left as it was.
    #[test]
    fn an_archive_opens_as_its_database() {
        let _one = unpacking();
        let d = std::env::temp_dir().join(format!("coxswain-cbv-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let cbh = test_base();
        let mut files: Vec<(String, Vec<u8>)> = vec![("Games.cbh\\pic.bmp".into(), vec![1, 2, 3])];
        for ext in ["cbh", "cbg", "cba", "cbp", "cbt"] {
            files.push((format!("Games.{ext}"), std::fs::read(cbh.with_extension(ext)).unwrap()));
        }
        let out = archive(&files);
        let cbv = d.join("Games.cbv");
        std::fs::write(&cbv, &out).unwrap();
        let lib = super::super::Library::open(&cbv).unwrap();
        while !lib.progress().done {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(lib.row(0).unwrap().white, "Morphy, Paul");
        assert_eq!(lib.game(0).unwrap().main_line().len(), 5);
        assert!(super::super::games::search_text(&cbv, 1 << 20).unwrap().contains("Morphy, Paul"));
        assert_eq!(std::fs::read(&cbv).unwrap(), out);
        // Cut short: an error, and nothing half unpacked is used.
        let cut = d.join("Cut.cbv");
        std::fs::write(&cut, &out[..out.len() - 10]).unwrap();
        assert!(unpacked(&cut).is_err());
        // Five newer archives do not take the files of one still read: the oldest unused go.
        let mine = unpacked(&cbv).unwrap();
        let others: Vec<PathBuf> = (0..5).map(|i| d.join(format!("Other{i}.cbv"))).collect();
        let theirs: Vec<Vec<PathBuf>> = others
            .iter()
            .map(|o| {
                std::fs::write(o, &out).unwrap();
                unpacked(o).unwrap()
            })
            .collect();
        assert!(mine[0].is_file(), "in use, kept");
        assert_eq!(lib.game(0).unwrap().main_line().len(), 5);
        assert!(!theirs[0][0].exists() && theirs[4][0].is_file(), "the oldest unused went");
        // Read no more: its files go when the next archive comes.
        drop(lib);
        std::fs::write(&others[0], [&out[..], &[0]].concat()).unwrap();
        unpacked(&others[0]).unwrap();
        assert!(!mine[0].exists(), "no longer in use, evicted");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Every game of a real archive (`COXSWAIN_CBV=/path/to/x.cbv`) read to its end. No real
    /// archive is in the repository.
    #[test]
    #[ignore]
    fn a_real_archive_reads_whole() {
        let p = PathBuf::from(std::env::var("COXSWAIN_CBV").unwrap());
        let (mut games, mut cut) = (0, vec![]);
        super::super::cbh::scan(&p, &|| false, &|_| {}, |g| {
            let text = super::super::cbh::pgn(&p, g.record).unwrap();
            games += 1;
            if text.contains(&crate::t!("chess.cbh_cut")) {
                cut.push(g.record);
            }
            true
        })
        .unwrap();
        eprintln!("{games} games, cut: {cut:?}");
        assert!(games > 0 && cut.is_empty());
    }
}
