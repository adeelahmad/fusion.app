// One file in a list (search results, the Library): what it is, its passages with the words found marked, and what
// else is known. The title opens it; anywhere else on the row shows it in the details beside the list.
import {useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Menu, MenuItem, MenuTrigger} from '@react-spectrum/s2/Menu';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import More from '@react-spectrum/s2/icons/More';
import {clock} from '../format';
import {usePlayer, type Track} from '../player';
import {navigate} from '../router';
import {DocThumb} from '../preview/DocView';
import {go} from '../shell/Shell';
import {Line} from '../shell/icons';
import {Card, findHref, hrefAt, mediaId, metaOf, Snippet, TYPE} from './model';

export type RowAction = 'details' | 'run' | 'collection' | 'export' | 'tag';

function Passage({c, s}: {c: Card; s: Snippet}) {
  let href = hrefAt(c, s);
  let where = s.t0 != null ? clock(s.t0) : s.page ? `Page ${s.page}` : s.label || '';
  return (
    <p className="fu-passage">
      {(s.speaker || where) && (
        <a href={href} onClick={e => {
          e.stopPropagation();
          go(e, href);
        }}>{s.speaker && <b>{s.speaker}</b>} {where}</a>
      )}{' '}
      {s.parts.map((p, i) => (p.hit ? <mark key={i}>{p.t}</mark> : <span key={i}>{p.t}</span>))}
    </p>
  );
}

/** A document is told from another by its first page. */
const paged = (c: Card) => c.type === 'document' && /^x\d/.test(c.ref);

/** A picture (or a video's frame), a document's first page; its kind's icon when the file is gone. */
export function Thumb({c, quiet}: {c: Card; quiet?: boolean}) {
  let [gone, setGone] = useState(false);
  if (paged(c)) {
    return <DocThumb d={{ref: c.ref, kind: c.type, name: c.name}} />;
  }
  return c.image && !gone ? <img src={c.image} alt={quiet ? '' : c.description || c.title} loading="lazy" onError={() => setGone(true)} />
    : <span className="fu-nothumb" aria-hidden><Line name={TYPE[c.type]?.icon || 'doc'} size={24} /></span>;
}

const trackOf = (c: Card, id: number): Track => ({id, name: c.name, duration: c.duration, video: c.type === 'video'});

/** The recordings in a list of results, for Next and Previous (`usePlayList`). */
export const tracksOf = (l: Card[]) => l.flatMap(c => {
  let id = mediaId(c);
  return id != null ? [trackOf(c, id)] : [];
});

function Picture({c}: {c: Card}) {
  let player = usePlayer();
  let id = mediaId(c);
  if (paged(c)) {
    return <a className="fu-rowpic fu-rowpage" href={hrefAt(c)} tabIndex={-1} aria-hidden onClick={e => go(e, hrefAt(c))}><Thumb c={c} quiet /></a>;
  }
  if (c.image) {
    return <a className="fu-rowpic" href={hrefAt(c)} tabIndex={-1} aria-hidden onClick={e => go(e, hrefAt(c))}><Thumb c={c} quiet /></a>;
  }
  if (id != null) {
    let on = player.track?.id === id && player.playing;
    let start = c.snippets.find(s => s.t0 != null)?.t0 ?? c.moment?.t0 ?? 0;
    return (
      <button type="button" className="fu-rowplay" aria-label={`${on ? 'Pause' : 'Play'} ${c.title}`} onClick={e => {
        e.stopPropagation();
        if (player.track?.id === id) {
          player.toggle();
        } else {
          player.play(trackOf(c, id!), Math.max(0, (start || 0) - 0.5));
        }
      }}><Line name={on ? 'pause' : 'play'} size={22} /></button>
    );
  }
  return <span className="fu-rowicon" aria-hidden><Line name={TYPE[c.type]?.icon || 'doc'} size={22} /></span>;
}

export function ResultRow({c, current, onPick, onAction}: {c: Card; current?: boolean; onPick?: () => void; onAction: (a: RowAction, c: Card) => void}) {
  // (the title already shows what its name matched)
  let passages = c.snippets.filter(s => s.label !== 'Name and details' || !s.parts.filter(p => p.hit).every(p => c.title.toLowerCase().includes(p.t.toLowerCase())));
  let seen = c.people.filter(p => p.how !== 'voice');
  let chips: string[] = [
    ...(c.by && !c.by.includes('words') && c.by.includes('meaning') ? ['Found by meaning'] : []),
    ...seen.slice(0, 3).map(p => `${p.name} ${p.how === 'seen' ? 'seen' : ''}`.trim()),
    ...(c.status && !['ok', 'english', ''].includes(c.status) ? [{failed: 'Not transcribed: it failed', unprocessed: 'Not transcribed yet', 'no speech': 'No speech', voices: 'Voices only', skipped: 'Skipped', invalid: 'The file is broken'}[c.status] || c.status] : [])
  ];
  return (
    <li className="fu-result" data-current={current || undefined} onClick={onPick}>
      <Picture c={c} />
      <div className="fu-resultbody">
        <h3><a href={hrefAt(c)} onClick={e => {
          e.stopPropagation();
          go(e, hrefAt(c));
        }}>{c.title}</a></h3>
        <p className="fu-resultmeta">{metaOf(c)}</p>
        {passages.slice(0, 3).map((s, i) => <Passage key={i} c={c} s={s} />)}
        {!passages.length && c.description && <p className="fu-passage">{c.description}</p>}
        {(chips.length > 0 || !!c.labels?.length) && (
          <div className="fu-resultchips">
            {(c.labels || []).slice(0, 4).map(l => <a key={l.href} href={l.href} onClick={e => {
              e.stopPropagation();
              go(e, l.href);
            }}>{l.name}</a>)}
            {chips.map(x => <span key={x}>{x}</span>)}
          </div>
        )}
      </div>
      <div onClick={e => e.stopPropagation()}>
        <MenuTrigger>
          <ActionButton isQuiet aria-label={`More for ${c.title}`}><More /></ActionButton>
          <Menu onAction={k => {
            if (k === 'open') {
              navigate(hrefAt(c));
            } else if (k === 'like') {
              navigate(findHref(`related:${c.ref}`));
            } else if (k === 'link') {
              navigator.clipboard?.writeText(window.location.origin + hrefAt(c)).then(() => ToastQueue.positive('Link copied', {timeout: 2500}), () => ToastQueue.negative('The browser didn’t allow copying.'));
            } else {
              onAction(k as RowAction, c);
            }
          }}>
            <MenuItem id="details"><Text>Show everything about it</Text></MenuItem>
            <MenuItem id="open"><Text>Open</Text></MenuItem>
            <MenuItem id="like"><Text>Find more like it</Text></MenuItem>
            <MenuItem id="tag"><Text>Tag it…</Text></MenuItem>
            <MenuItem id="run"><Text>Run a workflow on it…</Text></MenuItem>
            <MenuItem id="collection"><Text>Add to a collection…</Text></MenuItem>
            {mediaId(c) != null ? <MenuItem id="export"><Text>Export…</Text></MenuItem> : null}
            <MenuItem id="link"><Text>Copy a link to it</Text></MenuItem>
          </Menu>
        </MenuTrigger>
      </div>
    </li>
  );
}
