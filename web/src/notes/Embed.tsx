// A thing of Fusion's as a page of notes shows it, by what it is: a recording plays, a video shows its picture, a
// picture is seen, a document shows its first page and opens to be read, an email and a web page show how they start, and
// a collection shows what's in it (a person or a tag, its files). It's what the thing is now: a new title shows here too.
// The page keeps only the link (embedBlock.ts).
import {ReactNode, useCallback, useEffect, useRef, useState} from 'react';
import {useApi} from '../api';
import {countWords, type Things} from '../collections/model';
import {Markdown} from '../components/Markdown';
import {clock, plural} from '../format';
import {MentionLink} from '../mention/Said';
import {useEvents} from '../events';
import type {Note} from './model';
import {pathOf} from '../mention/refs';
import {HighlightCard} from '../pdf/HighlightCard';
import {Screen} from '../pages/file/Screen';
import {PlayHere} from '../components/PlayHere';
import {fileTrack, usePlayer} from '../player';
import {Card, metaOf, TYPE} from '../search/model';
import {Line, type LineIcon} from '../shell/icons';
import type {EmbedBox} from './embedBlock';
import './embed.css';
import './notes.css';

const SETS: Record<string, {label: string; icon: LineIcon}> = {
  c: {label: 'Collection', icon: 'folder'}, v: {label: 'Person', icon: 'people'}, e: {label: 'Topic', icon: 'tag'},
  h: {label: 'Home', icon: 'home'}, d: {label: 'Dataset', icon: 'data'}, t: {label: 'Tag', icon: 'tag'}
};

function Frame({icon, title, href, meta, fixed, lead, children}: {
  icon: LineIcon; title: string; href: string; meta: ReactNode; fixed: boolean; lead?: ReactNode; children?: ReactNode;
}) {
  return (
    <section className="fu-embed" aria-label={title} data-fixed={fixed}>
      <header>
        {lead || <span className="fu-embedicon"><Line name={icon} size={20} /></span>}
        <div className="fu-embedname">
          <a href={href}>{title}</a>
          <span>{meta}</span>
        </div>
      </header>
      {children}
    </section>
  );
}

export function Embed({b}: {b: EmbedBox}) {
  if (/^\/notes\/x\d+/.test(pathOf(b.url) || '')) {
    return <NoteEmbed b={b} />;
  }
  return /^[mx]\d/.test(b.ref) ? <FileEmbed b={b} /> : <SetEmbed b={b} />;
}

function Gone({b, error}: {b: EmbedBox; error?: string}) {
  return (
    <section className="fu-embed" data-fixed={b.fixed} role="note">
      <p className="fu-embednote">{error ? `${b.title || 'This file'} can’t be shown: ${error}` : `${b.title ? `“${b.title}”` : 'What was here'} isn’t in Fusion any more. Select this and press Delete to take it out of the page.`}</p>
    </section>
  );
}

/** A page inside this one: its name, on a line, as a way in. */
function NoteEmbed({b}: {b: EmbedBox}) {
  let res = useApi<Note>(`/api/my-notes/${b.ref}`);
  useEvents(ev => {
    if (ev?.type === 'my-notes') {
      res.reload();
    }
  });
  if (res.error || res.data?.trashed) {
    return res.data?.trashed ? <section className="fu-embed" data-fixed={b.fixed} role="note"><p className="fu-embednote">{`“${res.data.title}” is in the trash of your notes.`}</p></section> : <Gone b={b} />;
  }
  let line = (
    <a className="fu-embednoteline" data-fixed={b.fixed} href={`/notes/${b.ref}`} title="Press with ⌥ (Alt) to open it beside this note">
      {res.data?.icon ? <span aria-hidden>{res.data.icon}</span> : <Line name="doc" size={20} />}<b>{res.data?.title || b.title || 'Loading'}</b>
    </a>
  );
  let url = new URL(b.url, window.location.origin);
  let shown = url.searchParams.get('show') === 'words';
  let turn = () => {
    shown ? url.searchParams.delete('show') : url.searchParams.set('show', 'words');
    b.set?.(url.href);
  };
  return (
    <div className="fu-embednote2" data-shown={shown || undefined} data-fixed={b.fixed}>
      <div>{line}{b.set && <button type="button" className="fu-noteshow" aria-expanded={shown} onClick={turn}>{shown ? 'Only its name' : 'Show it here'}</button>}</div>
      {shown && <NoteWords of={b.ref} />}
    </div>
  );
}

/** What another note says now, read here and written there. */
function NoteWords({of}: {of: string}) {
  let res = useApi<{markdown: string}>(`/api/my-notes/${of}/markdown`);
  let later = useRef<ReturnType<typeof setTimeout>>(undefined);
  useEvents(ev => {
    if (ev?.type === 'page' && ev.target === of) {
      clearTimeout(later.current);
      later.current = setTimeout(res.reload, 500);
    }
  });
  useEffect(() => () => clearTimeout(later.current), []);
  let t = res.data?.markdown.trim();
  return (
    <div className="fu-embedwords">
      {res.error ? <p className="fu-embednote">{`It can’t be shown: ${res.error.message}`}</p> : t ? <Markdown text={t} /> : res.data ? <p className="fu-embednote">Nothing is written in it yet.</p> : null}
    </div>
  );
}

/** Its title, a file's without the extension. */
const named = (c: Card) => /^[mx]\d/.test(c.ref) ? c.title.replace(/\.[A-Za-z0-9]{1,5}$/, '') : c.title;

function FileEmbed({b}: {b: EmbedBox}) {
  let res = useApi<{results: Card[]}>(`/api/search/all?refs=${b.ref}`);
  let c = res.data?.results[0];
  if (!c) {
    return res.data || res.error ? <Gone b={b} error={res.error?.message} /> : <section className="fu-embed" data-fixed={b.fixed} aria-busy="true"><p className="fu-embednote">{b.title || 'Loading'}</p></section>;
  }
  let href = pathOf(b.url) || c.href;
  let at = Number(new URL(href, window.location.origin).searchParams.get('t')) || 0;
  let marked = Number(new URL(href, window.location.origin).searchParams.get('highlight'));
  if (marked) {
    return <section className="fu-embed" aria-label={`Highlight in ${named(c) || b.title}`} data-fixed={b.fixed}><HighlightCard id={marked} /></section>;
  }
  let title = named(c) || b.title;
  let p = {b, c, href, title, at};
  switch (c.type) {
    case 'recording':
    case 'video':
      return c.ref.startsWith('m') ? <Played {...p} /> : <Raw {...p} />;
    case 'picture':
      return (
        <Frame icon="picture" title={title} href={href} meta={metaOf(c)} fixed={b.fixed}>
          <Picture src={`/api/resources/${c.ref}/file`} spare={c.image} alt={c.description || title} />
        </Frame>
      );
    default:
      return <Read {...p} />;
  }
}

interface Shown {b: EmbedBox; c: Card; href: string; title: string; at: number}

function Played({b, c, href, title, at}: Shown) {
  let p = usePlayer();
  let id = Number(c.ref.slice(1));
  let {controls} = p;
  let bar = useCallback((n: HTMLElement | null) => (n ? controls(id, n) : undefined), [id, controls]);
  let video = c.type === 'video';
  let here = p.track?.id === id;
  let long = (here && p.duration) || c.duration || 0;
  let time = here ? p.time : at;
  let play = () => (here ? p.toggle() : p.play({id, name: c.name, duration: c.duration, video}, at || undefined));
  let playing = here && p.playing;
  return (
    <Frame icon={TYPE[c.type].icon} title={title} href={href} meta={metaOf(c)} fixed={b.fixed} lead={
      <button type="button" className="fu-embedplay" aria-label={playing ? `Pause ${title}` : `Play ${title}`} onClick={play}><Line name={playing ? 'pause' : 'play'} size={20} /></button>
    }>
      {video && <Screen fileId={id} captionQuery="" onPlay={play} />}
      <div className="fu-embedtime" ref={bar}>
        <input type="range" min={0} max={Math.max(1, Math.floor(long))} step={1} value={Math.min(Math.floor(time), Math.max(1, Math.floor(long)))} disabled={!long}
          aria-label={`Where in ${title}`} aria-valuetext={`${clock(time)} of ${clock(long)}`}
          onChange={e => {
            let t = Number(e.target.value);
            here ? p.seek(t) : p.play({id, name: c.name, duration: c.duration, video}, t);
          }} />
        <span>{`${clock(time)} / ${clock(long)}`}</span>
      </div>
      {here && p.error && <p className="fu-embednote" role="alert">{p.error}</p>}
    </Frame>
  );
}

/** A recording or video that isn't transcribed. */
function Raw({b, c, href, title}: Shown) {
  let src = `/api/resources/${c.ref}/file`;
  return (
    <Frame icon={TYPE[c.type].icon} title={title} href={href} meta={metaOf(c)} fixed={b.fixed}>
      <PlayHere track={fileTrack(c.ref, title, src, c.type === 'video', href)} duration={c.duration} />
    </Frame>
  );
}

function Picture({src, spare, alt}: {src: string; spare: string | null; alt: string}) {
  // (what a browser can't draw, a HEIC say, has a picture made of it)
  let [at, setAt] = useState<string | null>(src);
  return at ? <img src={at} alt={alt} loading="lazy" onError={() => setAt(spare && at !== spare ? spare : null)} /> : <p className="fu-embednote">This picture can’t be shown here. Open it to see what Fusion knows about it.</p>;
}

interface Start {blocks: {id: number; text: string}[]}

function Read({b, c, href, title}: Shown) {
  let [open, setOpen] = useState(false);
  let pdf = /\.pdf$/i.test(c.name);
  let start = useApi<Start>(c.image && pdf ? null : `/api/resources/${c.ref}/reader?limit=3`);
  let name = c.type === 'email' ? c.email?.subject || title : title;
  // (often starts with its own title, which is right above)
  let blocks = (start.data?.blocks || []).map(x => x.text).join('\n');
  let text = (blocks.startsWith(name) ? blocks.slice(name.length) : blocks).trim().slice(0, 480) || c.description || '';
  return (
    <Frame icon={TYPE[c.type].icon} title={name} href={href} meta={metaOf(c)} fixed={b.fixed}>
      {open ? <iframe src={`/api/resources/${c.ref}/file`} title={title} /> : c.image && c.type !== 'email' ? <a className="fu-embedpage" href={href} tabIndex={-1} aria-hidden="true"><img src={c.image} alt="" loading="lazy" /></a>
        : text && <p className="fu-embedtext">{text}</p>}
      {pdf && <button type="button" className="fu-embedmore" aria-expanded={open} onClick={() => setOpen(!open)}>{open ? 'Close it' : 'Read it here'}</button>}
    </Frame>
  );
}

/** Things that hold others: a collection's first, a person's or a tag's newest, each opening its own page. */
function SetEmbed({b}: {b: EmbedBox}) {
  let kind = b.ref.startsWith('tag:') ? 't' : b.ref[0];
  let known = useApi<{refs: {ref: string; name: string; type?: string; href: string | null}[]}>('cve'.includes(kind) ? `/api/refs?ids=${b.ref}` : null);
  let r = known.data?.refs[0];
  let name = r?.name || (kind === 't' ? b.ref.slice(4) : b.title);
  let by = {v: 'person', t: 'tag'}[kind];
  let per = b.fixed ? 3 : 6;
  let found = useApi<{total: number; results: Card[]}>(by && (kind === 't' || r) ? `/api/search/all?${by}=${encodeURIComponent(name)}&every=1&sort=newest&quiet=1&per=${per}` : null);
  // (a collection: all it holds, in the order it's kept in)
  let held = useApi<Things>(kind === 'c' && r ? `/api/collections/${b.ref.slice(1)}/things?per=${per}` : null);
  let cards = held.data?.items || found.data?.results || [];
  let count = held.data ? countWords(held.data.counts) : found.data ? plural(found.data.total, 'file') : '';
  if (known.data && !r) {
    return <Gone b={b} />;
  }
  let href = r?.href || pathOf(b.url) || '/';
  let of = SETS[kind];
  return (
    <Frame icon={of.icon} title={name} href={href} fixed={b.fixed} meta={[kind === 'e' && r?.type ? r.type : of.label, count].filter(Boolean).join(', ')}>
      {!!cards.length && (
        <ul className="fu-embedset">
          {cards.map(c => (
            <li key={c.ref}>
              {c.image ? <img src={c.image} alt="" loading="lazy" /> : <span className="fu-embedthumb"><Line name={TYPE[c.type].icon} size={20} /></span>}
              <MentionLink href={c.href}>{named(c)}</MentionLink>
              <span>{TYPE[c.type].label}</span>
            </li>
          ))}
        </ul>
      )}
    </Frame>
  );
}
