// One post, opened: its words made safe in a frame, and what can be done with it.
import {useEffect, useRef, useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post as send} from '../api';
import {Frame} from '../mail/Frame';
import {Tap} from '../mail/bits';
import {dateTime} from '../format';
import {Linked} from '../mention/Linked';
import {pageOf} from '../mention/refs';
import {navigate} from '../router';
import {Line} from '../shell/icons';
import {oops, Post} from './model';

export function Reader({p, onBack, onStep, newer, older, onStar, onRead, onChange}: {
  p: Post; onBack: () => void; onStep: (by: 1 | -1) => void; newer: boolean; older: boolean; onStar: () => void; onRead: (read: boolean) => void; onChange: (p: Post) => void;
}) {
  let [busy, setBusy] = useState(false);
  let head = useRef<HTMLHeadingElement>(null);
  useEffect(() => head.current?.focus({preventScroll: true}), [p.id]);
  let keep = async (episode: boolean) => {
    setBusy(true);
    try {
      let r = await send<{post: Post}>(`/api/feeds/posts/${p.id}/keep`, {episode});
      onChange(r.post);
      ToastQueue.positive(episode ? 'The episode is in your library. What’s said in it is written down next.' : 'It’s in your library', {timeout: 5000});
    } catch (e) {
      oops(e);
    } finally {
      setBusy(false);
    }
  };
  let file = p.ref && pageOf(p.ref);
  return (
    <article className="fu-mailconv fu-feedpost" aria-label={p.title}>
      <div className="fu-mailbar" role="toolbar" aria-label="This post">
        <Tap icon="back" label="Back to the list" hint="u" onPress={onBack} />
        <Tap icon="star" label={p.starred ? 'Take the star off' : 'Star it, and keep it in your library'} hint="s" pressed={p.starred} filled={p.starred} onPress={onStar} />
        <Tap icon={p.read ? 'unread' : 'mail'} label={p.read ? 'Mark as unread' : 'Mark as read'} hint="m" onPress={() => onRead(!p.read)} />
        <span className="fu-feedsteps">
          <Tap icon="prev" label="Newer" hint="k" disabled={!newer} onPress={() => onStep(-1)} />
          <Tap icon="next" label="Older" hint="j" disabled={!older} onPress={() => onStep(1)} />
        </span>
      </div>
      <div className="fu-mailread fu-feedread">
        <header>
          <h1 ref={head} tabIndex={-1}>{p.title}</h1>
          <p>{[p.site, p.author !== p.site && p.author, dateTime(p.dated)].filter(Boolean).join(', ')}</p>
          <div className="fu-feeddo">
            {p.link && <a className="fu-btn fu-sm" href={p.link} target="_blank" rel="noreferrer"><Line name="grow" size={16} />Open the site</a>}
            {file ? (
              <a className="fu-btn fu-sm" href={file} onClick={e => {
                if (!e.metaKey && !e.ctrlKey) {
                  e.preventDefault();
                  navigate(file!);
                }
              }}><Line name={p.whole ? 'play' : 'library'} size={16} />{p.whole ? 'Play the episode' : 'Open in your library'}</a>
            ) : p.kept ? <span role="status">In your library soon</span> : !p.episode && <button type="button" className="fu-btn fu-sm" disabled={busy} onClick={() => keep(false)}><Line name="add" size={16} />{busy ? 'Keeping it' : 'Keep in your library'}</button>}
            {p.episode && !p.whole && (
              <button type="button" className="fu-btn fu-sm" disabled={busy} title="Downloads it, and writes down what is said" onClick={() => keep(true)}>
                <Line name="download" size={16} />{busy ? 'Downloading' : p.episode === 'video' ? 'Download the video' : 'Download the episode'}
              </button>
            )}
          </div>
        </header>
        <Frame key={`${p.id}-${p.kept}`} src={`/api/feeds/posts/${p.id}/html`} title={p.title} fold={false} />
        {p.ref && <Linked of={p.ref} />}
      </div>
    </article>
  );
}
