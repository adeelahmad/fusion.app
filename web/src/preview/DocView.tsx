// A document as it looks, wherever one is shown (Documents, a person's page, Docs, its own page): a PDF by its pages, a
// picture as it is, a Word file laid out as Word does, a spreadsheet as tables, anything else as its words on a page.
// It's read from the file itself (/api/resources/{id}/shown), so it shows before any workflow has read it.
import {Suspense, lazy, useEffect, useRef, useState} from 'react';
import type {ReactNode} from 'react';
import {useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {plural} from '../format';
import {Line, type LineIcon} from '../shell/icons';
import './preview.css';

const EmailOf = lazy(() => import('../resources/EmailOf').then(m => ({default: m.EmailOf})));

export interface Doc {ref: string; kind: string; name: string | null; title?: string | null}
interface Part {n: number; title: string | null; level: number | null; text: string}
interface Sheet {name: string | null; rows: string[][]; more: boolean}
interface Shown {
  as: 'pages' | 'sheets' | 'text'; format: string; pages?: [number, number][]; sheets?: Sheet[]; part?: string; parts?: Part[]; more?: boolean;
}

const PICTURE = /\.(jpe?g|png|gif|webp|heic|heif|avif|tiff?|bmp)$/i;
const PDF = /\.pdf$/i;
/** What has words or rows to show small; anything else shows its icon. */
const WORDS = /\.(docx?|dotx|rtf|odt|xlsx?|xlsm|ods|csv|tsv|pptx?|odp|txt|md|markdown|html?|epub)$/i;
export const isPicture = (d: Doc) => d.kind === 'image' || PICTURE.test(d.name || '');
const about = (d: Doc) => d.title || d.name || 'the document';

/** Whether it has been near what's on the screen: a page or a small picture is asked for only then. */
function useNear<T extends HTMLElement>() {
  let ref = useRef<T>(null);
  let [near, setNear] = useState(false);
  useEffect(() => {
    if (near || !ref.current) {
      return;
    }
    let seen = new IntersectionObserver(es => es.some(e => e.isIntersecting) && setNear(true), {rootMargin: '400px'});
    seen.observe(ref.current);
    return () => seen.disconnect();
  }, [near]);
  return [ref, near] as const;
}

function PdfPage({d, n, of, size, wide}: {d: Doc; n: number; of: number; size: [number, number]; wide: number}) {
  let [box, near] = useNear<HTMLDivElement>();
  let [bad, setBad] = useState(false);
  return (
    <div ref={box} className="fu-pvpage" style={{aspectRatio: `${size[0]} / ${size[1]}`}}>
      {bad ? <p>{`Page ${n} can’t be drawn. Open the file to see it.`}</p>
        : near && <img src={`/api/resources/${d.ref}/pages/${n}/image?w=${wide}`} alt={`Page ${n} of ${of}`} decoding="async" onError={() => setBad(true)} />}
    </div>
  );
}

function Pages({d, sizes, wide}: {d: Doc; sizes: [number, number][]; wide: number}) {
  return <>{sizes.map((s, i) => <PdfPage key={i} d={d} n={i + 1} of={sizes.length} size={s} wide={wide} />)}</>;
}

/** A Word file laid out: its fonts, tables, pictures and pages. Its words alone when it can't be. */
function Word({d, spare}: {d: Doc; spare: ReactNode}) {
  let box = useRef<HTMLDivElement>(null);
  let [state, setState] = useState<'reading' | 'shown' | 'bad'>('reading');
  useEffect(() => {
    let on = true;
    let into = document.createElement('div');
    let fit = () => {
      let page = into.querySelector<HTMLElement>('section.fu-docx');
      if (page && box.current) {
        into.style.setProperty('zoom', '1');
        into.style.setProperty('zoom', String(Math.min(1.5, box.current.clientWidth / page.offsetWidth)));
      }
    };
    let watch = new ResizeObserver(fit);
    void (async () => {
      try {
        let [{renderAsync}, file] = await Promise.all([import('docx-preview'), fetch(`/api/resources/${d.ref}/file`)]);
        if (!file.ok) {
          throw new Error(String(file.status));
        }
        // (nothing in it runs: no HTML of its own, and only links that lead somewhere ordinary)
        await renderAsync(await file.blob(), into, into, {className: 'fu-docx', inWrapper: false, renderAltChunks: false, useBase64URL: true, renderComments: false});
        for (let a of into.querySelectorAll('a')) {
          let to = a.getAttribute('href') || '';
          if (/^(https?:|mailto:|tel:)/i.test(to)) {
            a.target = '_blank';
            a.rel = 'noreferrer';
          } else {
            a.removeAttribute('href');
          }
        }
        if (on && box.current) {
          box.current.replaceChildren(into);
          setState('shown');
          watch.observe(box.current);
        }
      } catch {
        if (on) {
          setState('bad');
        }
      }
    })();
    return () => {
      on = false;
      watch.disconnect();
    };
  }, [d.ref]);
  if (state === 'bad') {
    return <>{spare}</>;
  }
  return <>{state === 'reading' && <Loading label="Opening it" />}<div ref={box} className="fu-pvword" /></>;
}

function Sheets({sheets}: {sheets: Sheet[]}) {
  let [at, setAt] = useState(0);
  let s = sheets[at];
  if (!s) {
    return <p className="fu-pvnote">There’s nothing in it.</p>;
  }
  let wide = Math.max(1, ...s.rows.map(r => r.length));
  return (
    <div className="fu-pvsheet">
      {sheets.length > 1 && <div className="fu-pvtabs" role="group" aria-label="Sheets">{sheets.map((x, i) => <button key={i} type="button" aria-pressed={i === at} onClick={() => setAt(i)}>{x.name || `Sheet ${i + 1}`}</button>)}</div>}
      <table aria-label={s.name || 'The rows'}>
        <tbody>{s.rows.map((r, i) => <tr key={i}>{Array.from({length: wide}, (_, j) => (i ? <td key={j}>{r[j]}</td> : <th key={j} scope="col">{r[j]}</th>))}</tr>)}</tbody>
      </table>
      {s.more && <p className="fu-pvnote">{`The first ${plural(s.rows.length, 'row')}. Open the file for the rest.`}</p>}
    </div>
  );
}

function Words({parts, part, more}: {parts: Part[]; part?: string; more?: boolean}) {
  let some = parts.filter(p => p.text.trim() || p.title);
  if (!some.length) {
    return <p className="fu-pvnote">There are no words in it.</p>;
  }
  let paged = part === 'slide' || part === 'page';
  let name = part === 'slide' ? 'Slide' : 'Page';
  let one = (p: Part) => (
    <div key={p.n}>
      {p.title && <h3 data-level={Math.min(3, p.level || 1)}>{p.title}</h3>}
      <p dir="auto">{p.title && p.text.trimStart().startsWith(p.title) ? p.text.trimStart().slice(p.title.length).trimStart() : p.text}</p>
    </div>
  );
  return (
    <>
      {paged ? some.map(p => <section key={p.n} className="fu-pvpaper" aria-label={`${name} ${p.n}`}>{one(p)}<i>{`${name} ${p.n}`}</i></section>) : <section className="fu-pvpaper">{some.map(one)}</section>}
      {more && <p className="fu-pvnote">That’s how it starts. Open the file for the rest.</p>}
    </>
  );
}

/** What was read in it, for one whose file can't be shown now. */
function ReadBefore({d, error, retry}: {d: Doc; error: any; retry: () => void}) {
  let r = useApi<{blocks: {id: number; text: string}[]}>(`/api/resources/${d.ref}/reader?limit=60`);
  if (!r.data && !r.error) {
    return <Loading />;
  }
  return r.data?.blocks.length ? (
    <><p className="fu-pvnote">{`${String(error?.message || error)} These are the words Fusion read in it before.`}</p>
      <section className="fu-pvpaper">{r.data.blocks.map(b => <p key={b.id} dir="auto">{b.text}</p>)}</section></>
  ) : <ErrorNote error={error} onRetry={retry} />;
}

function Inside({d, wide}: {d: Doc; wide: number}) {
  let res = useApi<Shown>(`/api/resources/${d.ref}/shown`);
  let v = res.data;
  if (res.error) {
    return <ReadBefore d={d} error={res.error} retry={res.reload} />;
  }
  if (!v) {
    return <Loading label="Opening it" />;
  }
  if (v.as === 'pages') {
    return <Pages d={d} sizes={v.pages || []} wide={wide} />;
  }
  if (v.as === 'sheets') {
    return <Sheets sheets={v.sheets || []} />;
  }
  let words = <Words parts={v.parts || []} part={v.part} more={v.more} />;
  return v.format === 'docx' ? <Word d={d} spare={words} /> : words;
}

function Picture({d}: {d: Doc}) {
  // (a kind of picture the browser can't draw, such as an iPhone's, shows as the copy Photos makes)
  let from = [`/api/resources/${d.ref}/file`, `/api/gallery/small/${d.ref}?side=1600`];
  let [i, setI] = useState(0);
  return i < from.length ? <img className="fu-pvpicture" src={from[i]} alt={about(d)} onError={() => setI(i + 1)} />
    : <p className="fu-pvnote">The picture isn’t on this computer now, or can’t be read. Open the file to see more about it.</p>;
}

/** The document itself. `tall`: as long as it is, on a page of its own; otherwise it scrolls in a box. */
export function DocView({d, tall, wide = 1100}: {d: Doc; tall?: boolean; wide?: number}) {
  return (
    <div className="fu-pv" data-tall={tall || undefined} role="region" aria-label={`What’s in ${about(d)}`} tabIndex={0}>
      {d.kind === 'email' ? <Suspense fallback={<Loading />}><EmailOf target={d.ref} /></Suspense>
        : isPicture(d) ? <Picture d={d} /> : <Inside key={d.ref} d={d} wide={wide} />}
    </div>
  );
}

/** Its first words or rows on a page the size of a stamp. */
function Start({d, none}: {d: Doc; none: ReactNode}) {
  let res = useApi<Shown>(`/api/resources/${d.ref}/shown?chars=700`);
  let v = res.data;
  let sheet = v?.sheets?.find(s => s.rows.length);
  let words = v?.parts?.map(p => [p.title && !p.text.trimStart().startsWith(p.title) ? p.title : '', p.text].filter(Boolean).join('\n')).join('\n\n').trim();
  if (v?.as === 'pages') {
    return <FirstPage d={d} none={none} />;
  }
  if (sheet) {
    return <span className="fu-pvstart"><table><tbody>{sheet.rows.slice(0, 14).map((r, i) => <tr key={i}>{r.slice(0, 5).map((c, j) => <td key={j}>{c}</td>)}</tr>)}</tbody></table></span>;
  }
  return words ? <span className="fu-pvstart" dir="auto">{words}</span> : <>{none}</>;
}

function FirstPage({d, none}: {d: Doc; none: ReactNode}) {
  let [bad, setBad] = useState(false);
  return bad ? <>{none}</> : <img src={isPicture(d) ? `/api/gallery/small/${d.ref}?side=320` : `/api/resources/${d.ref}/pages/1/image?w=360`} alt="" decoding="async" onError={() => setBad(true)} />;
}

/** The first page, small: what tells one document from another in a list. Its kind's icon until then, or without one.
 * It says nothing to a screen reader: the name beside it does. */
export function DocThumb({d, icon = 'doc'}: {d: Doc; icon?: LineIcon}) {
  let [box, near] = useNear<HTMLSpanElement>();
  let none = <span className="fu-pvicon"><Line name={icon} size={26} /></span>;
  let page = isPicture(d) || PDF.test(d.name || '');
  return (
    <span ref={box} className="fu-pvthumb" data-picture={isPicture(d) || undefined} aria-hidden>
      {!near ? none : page ? <FirstPage key={d.ref} d={d} none={none} /> : d.kind !== 'email' && WORDS.test(d.name || '') ? <Start key={d.ref} d={d} none={none} /> : none}
    </span>
  );
}
