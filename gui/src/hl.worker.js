// Highlights text off the page's thread: [source, language] in, HTML out. The language's
// grammar is loaded first when it is not in the bundle.
// `{ chunk: [source, language] }`: a preview's chunk of lines, in that language only (null when
// it has no grammar), illegal parts left as they are.
import { highlight, hljs } from "./hl.js";
import { load } from "./grammars.js";

onmessage = async ({ data }) => {
  if (data?.chunk) {
    const [src, lang] = data.chunk;
    try {
      await load(lang).catch(() => {});
      postMessage(hljs.getLanguage(lang) ? hljs.highlight(src, { language: lang, ignoreIllegals: true }).value : null);
    } catch {
      postMessage(null);
    }
    return;
  }
  const [src, lang] = data;
  await load(lang);
  postMessage(highlight(src, lang));
};
