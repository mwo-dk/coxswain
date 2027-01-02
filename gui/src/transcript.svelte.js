// A recording's transcript in the preview (Transcribe speech): asked of the search helper.

/** How many times files were handed over to be transcribed: an open preview then asks anew. */
let handed = $state(0);

/** How often in a row no answer is asked again while a file is queued: the helper is late, busy or
 *  starting again. Bounded, as *Let the rest go* gives none either, and then for good. */
export const LOST = 5;

/** Files handed over or last seen queued: shown again, no first answer is asked for again too. Any
 *  other recording is asked about once. */
const queued = new Set();

/** Hand `files` to the helper to transcribe: how many it took. */
export async function handOver(files, invoke) {
  const n = await invoke("transcribe", { files });
  for (const f of files) queued.add(f);
  handed++;
  return n;
}

/** The transcript of `path()` (null: none to ask for) as `.now`, asked again every few seconds
 *  while it is waiting or under way. Called while a component is set up. */
export function follow(path, invoke, first = 150, every = 3000) {
  let now = $state(null);
  let of = null, seen = handed, left = 0;
  $effect(() => {
    const cur = path();
    if (cur !== of) {
      now = null;
      left = queued.has(cur) ? LOST : 0;
    }
    of = cur;
    if (handed !== seen) left = LOST;
    seen = handed;
    if (!cur) return;
    let timer, over = false;
    const ask = async () => {
      const tr = await invoke("transcript", { path: cur }).catch(() => null);
      if (over) return;
      const waits = tr && !tr.finished && !tr.failed;
      const lost = !tr && left > 0;
      left = waits ? LOST : lost ? left - 1 : 0;
      if (waits) queued.add(cur);
      else if (!lost) queued.delete(cur);
      if (!lost) now = tr;
      if (waits || lost) timer = setTimeout(ask, every);
    };
    timer = setTimeout(ask, first);
    return () => {
      over = true;
      clearTimeout(timer);
    };
  });
  return { get now() { return now; } };
}
