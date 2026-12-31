// A formula in an answer (`\(E = mc^2\)`), as the browser's own maths. KaTeX reads it, fetched the first time there is
// one; until then, and when it can't be read, it stays as written.
import {useEffect, useState} from 'react';

export function Formula({tex, block}: {tex: string; block?: boolean}) {
  let [html, setHtml] = useState('');
  useEffect(() => {
    let here = true;
    import('katex').then(k => {
      let made = k.default.renderToString(tex, {output: 'mathml', displayMode: !!block, throwOnError: true, trust: false, maxExpand: 200});
      if (here) {
        setHtml(made);
      }
    }).catch(() => here && setHtml(''));
    return () => {
      here = false;
    };
  }, [tex, block]);
  let as = block ? {display: 'block', overflowX: 'auto'} as const : undefined;
  // (KaTeX's own output: it escapes what it was given, and `trust: false` keeps links and HTML out)
  return html ? <span style={as} dangerouslySetInnerHTML={{__html: html}} /> : <code style={as}>{tex}</code>;
}
