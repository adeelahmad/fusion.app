// What a thing is linked with (ADR-197), on its page: everything that mentions it, wherever that was written, what it was
// linked with by hand, and what it mentions itself. And a box to link it with something: a name, with an @ or without.
import {ReactNode, useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {del, post, useApi} from '../api';
import {useEvents} from '../events';
import {Line, type LineIcon} from '../shell/icons';
import {usePicker} from './at';
import {MentionLink} from './Said';
import './mention.css';

interface Link {
  ref: string; kind: string; name: string; href: string;
  /** What it's written in there (a comment, a to-do), and the words; null: linked by hand, or mentioned from here. */
  what: string | null; said: string; from: boolean; mine: boolean;
}

/** Each kind of thing: its icon, and what it's called. */
const KINDS: Record<string, [LineIcon, string]> = {
  recording: ['mic', 'Recording'], file: ['doc', 'File'], person: ['people', 'Person'], entity: ['graph', 'In the graph'], collection: ['folder', 'Collection'],
  home: ['home', 'Home'], dataset: ['data', 'Dataset'], tag: ['tag', 'Tag'], workflow: ['bolt', 'Workflow'], day: ['calendar', 'Day'], todo: ['check', 'To-do'],
  date: ['calendar', 'Day to remember'], event: ['calendar', 'Event'], contact: ['people', 'Contact'], mail: ['mail', 'Email'], folder: ['folder', 'Folder'], chat: ['chats', 'Chat']
};
/** What was written there. */
const WHERE: Record<string, string> = {comment: 'Comment', note: 'Note', description: 'Description', promise: 'Catch up', notes: 'Notes'};

/** What's under a name: where it was written and the words, else what kind of thing it is. */
function about(l: Link): string {
  let where = l.what && WHERE[l.what];
  return where ? `${where}${l.said && l.said !== l.name ? `: ${l.said}` : ''}` : KINDS[l.kind]?.[1] || '';
}

/** Whether something that happened may have changed what's linked. */
const CHANGES = ['links', 'todos', 'page', 'notes', 'homes', 'collections'];

/** `heading` false: the page has said "Links" already. `after`: more, under the list. */
export function Linked({of, heading = true, after}: {of: string; heading?: boolean; after?: ReactNode}) {
  let res = useApi<{of: string; links: Link[]}>(`/api/links?of=${encodeURIComponent(of)}`);
  useEvents(ev => {
    if (CHANGES.includes(ev?.type)) {
      res.reload();
    }
  });
  let set = async (other: string, on: boolean) => {
    try {
      await (on ? post('/api/links', {a: of, b: other}) : del(`/api/links?a=${encodeURIComponent(of)}&b=${encodeURIComponent(other)}`));
      res.reload();
    } catch (e) {
      ToastQueue.negative(e instanceof Error ? e.message : String(e));
    }
  };
  let off = (l: Link) => set(l.ref, false).then(() => ToastQueue.neutral(`“${l.name}” isn’t linked any more`, {
    timeout: 8000, actionLabel: 'Undo', shouldCloseOnAction: true, onAction: () => { set(l.ref, true); }
  }));
  let links = res.data?.links || [];
  return (
    <section className="fu-linked" aria-label="Links">
      {heading && <h3>Links</h3>}
      <LinkBox of={res.data?.of || of} onLink={ref => set(ref, true)} />
      {links.length > 0 && <ul>
        {links.map(l => (
          <li key={l.ref}>
            <Line name={KINDS[l.kind]?.[0] || 'doc'} size={18} />
            <div><MentionLink href={l.href}>{l.name}</MentionLink><span>{about(l)}</span></div>
            {l.mine && <button type="button" className="fu-iconbtn" aria-label={`Unlink ${l.name}`} title="Unlink" onClick={() => off(l)}><Line name="close" size={18} /></button>}
          </li>
        ))}
      </ul>}
      {after}
    </section>
  );
}

function LinkBox({of, onLink}: {of: string; onLink: (ref: string) => void}) {
  let [text, setText] = useState('');
  let [on, setOn] = useState(false);
  let at = usePicker({
    q: on ? text.replace(/^\s*@/, '') : null, without: of,
    onPick: f => {
      setText('');
      setOn(false);
      onLink(f.ref);
    },
    onShut: () => setOn(false)
  });
  return (
    <div className="fu-atbox" onKeyDownCapture={at.onKey} onBlur={() => setOn(false)}>
      <input type="text" role="combobox" autoComplete="off" aria-label="Link to" aria-expanded={at.open} {...at.aria}
        placeholder="Link a person, a file, a to-do or anything else" value={text}
        onClick={() => setOn(true)} onFocus={e => e.currentTarget.matches(':focus-visible') && setOn(true)}
        onChange={e => {
          setText(e.target.value);
          setOn(true);
        }} />
      {at.list}
    </div>
  );
}
