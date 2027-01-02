// A recording's transcript in the preview (Transcribe speech): asked of the search helper.

/** How many times files were handed over to be transcribed: an open preview then asks anew. */
let handed = $state(0);

/** Hand `files` to the helper to transcribe: how many it took. */
export async function handOver(files, invoke) {
  const n = await invoke("transcribe", { files });
  handed++;
  return n;
}

/** The transcript of `path()` (null: none to ask for) as `.now`, asked again every few seconds
 *  while it is waiting or under way. Called while a component is set up. */
export function follow(path, invoke, first = 150, every = 3000) {
  let now = $state(null);
  let of = null;
  $effect(() => {
    const cur = path();
    handed;
    if (cur !== of) now = null;
    of = cur;
    if (!cur) return;
    let timer, over = false;
    const ask = async () => {
      const tr = await invoke("transcript", { path: cur }).catch(() => null);
      if (over) return;
      now = tr;
      if (tr && !tr.finished && !tr.failed) timer = setTimeout(ask, every);
    };
    timer = setTimeout(ask, first);
    return () => {
      over = true;
      clearTimeout(timer);
    };
  });
  return { get now() { return now; } };
}
