// The list of conversations: a line each on a computer, three on a phone. A row opens it; the box, the star and what
// shows as the pointer passes act on it where it is.
import {Fragment, memo} from 'react';
import {dateTime} from '../format';
import {Line} from '../shell/icons';
import {Draft, FileOf, names, people, nameIn, Row, short, soon, View, waited} from './model';
import {Code, Tap, When} from './bits';
import {fileHref, iconOf} from './Documents';

export type RowAct = 'star' | 'unstar' | 'archive' | 'trash' | 'read' | 'unread' | 'inbox' | 'delete';

const FILES = 2;

export const Conversations = memo(function Conversations({rows, view, picked, at, href, onOpen, onPick, onAct, onSnooze}: {
  rows: Row[]; view: View; picked: Set<number>; at: number; href: (r: Row) => string; onOpen: (r: Row) => void; onPick: (r: Row, on: boolean, range: boolean) => void;
  onAct: (r: Row, what: RowAct) => void; onSnooze: (r: Row, at: Date | null) => void;
}) {
  let sent = view === 'sent' || view === 'drafts';
  let away = view === 'trash' || view === 'spam';
  return (
    <ul className="fu-maillist" aria-label="Conversations, newest first">
      {rows.map((r, i) => {
        let from = sent && r.to ? [{name: `To: ${people(r.to).map(nameIn).slice(0, 3).join(', ')}`, unread: false}] : names(r);
        let subject = r.subject || '(no subject)';
        let id = `fu-mail-${r.thread}`;
        return (
          <li key={r.thread} data-unread={r.unread || undefined} data-picked={picked.has(r.thread) || undefined} data-at={i === at || undefined}>
            <label className="fu-mailpick" title="Select">
              <input type="checkbox" checked={picked.has(r.thread)} aria-labelledby={id} onChange={() => {}} onClick={e => onPick(r, !picked.has(r.thread), e.shiftKey)} />
            </label>
            <Tap icon="star" label={r.starred ? `Take the star off ${subject}` : `Star ${subject}`} pressed={r.starred} filled={r.starred} onPress={() => onAct(r, r.starred ? 'unstar' : 'star')} />
            <a id={id} className="fu-mailopen" href={href(r)} onClick={e => {
              if (!e.metaKey && !e.ctrlKey && !e.shiftKey && !e.button) {
                e.preventDefault();
                onOpen(r);
              }
            }}>
              <span className="fu-mailfrom">
                {r.unread && <span className="fu-sr-only">Unread. </span>}
                {from.map((f, n) => <Fragment key={n}>{n > 0 && ', '}<span data-new={f.unread || undefined} data-draft={f.name === 'Draft' || undefined}>{f.name}</span></Fragment>)}
                {r.count > 1 && <small aria-label={`${r.count} messages`}>{r.count}</small>}
              </span>
              <span className="fu-mailline">{r.unanswered && <span className="fu-maillabel">{waited(r.unanswered)}</span>}{r.muted && <span className="fu-maillabel" data-quiet>Muted</span>}<b>{r.important && <span className="fu-mailmark" title={(r.important_why || []).join('; ') || 'Important'}><Line name="important" size={16} /><span className="fu-sr-only">Important. </span></span>}{subject}</b>{r.snippet && <span className="fu-mailsnip">{r.snippet}</span>}</span>
              <span className="fu-maildate" title={r.dated ? dateTime(r.dated) : ''}>
                {r.attachments.length > 0 && <Line name="attach" size={16} />}
                {r.snoozed ? <span className="fu-mailback">{soon(new Date(r.snoozed * 1000))}</span> : short(r.dated)}
              </span>
            </a>
            {(r.attachments.length > 0 || r.code) && <Files files={r.attachments} code={r.code} />}
            <span className="fu-mailhover">
              {away ? <Tap icon="inbox" label="Move to the inbox" onPress={() => onAct(r, 'inbox')} /> : view === 'archive' || view === 'sent' ? null : <Tap icon="archive" label="Archive" onPress={() => onAct(r, 'archive')} />}
              <Tap icon="bin" label={view === 'trash' ? 'Delete for good' : 'Move to the bin'} onPress={() => onAct(r, view === 'trash' ? 'delete' : 'trash')} />
              <Tap icon={r.unread ? 'mail' : 'unread'} label={r.unread ? 'Mark as read' : 'Mark as unread'} onPress={() => onAct(r, r.unread ? 'read' : 'unread')} />
              {!away && !sent && <When icon="clock" label="Snooze it" onPick={at => onSnooze(r, at)} back={r.snoozed ? () => onSnooze(r, null) : undefined} />}
            </span>
          </li>
        );
      })}
    </ul>
  );
});

function Files({files, code}: {files: FileOf[]; code: string | null}) {
  return (
    <span className="fu-mailclips">
      {code && <Code code={code} />}
      {files.slice(0, FILES).map(f => (
        <a key={`${f.id}-${f.n}`} href={fileHref(f.id, f.n)} target="_blank" rel="noreferrer" title={f.name}><Line name={iconOf(f.mime)} size={16} /><span>{f.name}</span></a>
      ))}
      {files.length > FILES && <small>{`+${files.length - FILES}`}</small>}
    </span>
  );
}

const STATE: Record<string, string> = {draft: 'Draft', waiting: 'Waiting to go', sending: 'Sending', failed: 'Didn’t go', unsure: 'May not have gone'};

/** What's being written here, and what waits to go or didn't. */
export function Drafts({drafts, onOpen, onDelete}: {drafts: Draft[]; onOpen: (d: Draft) => void; onDelete: (d: Draft) => void}) {
  return (
    <ul className="fu-maillist" data-drafts aria-label="Drafts">
      {drafts.map(d => (
        <li key={d.id}>
          <span className="fu-mailpick" /><span className="fu-mailtap" />
          <button type="button" className="fu-mailopen" onClick={() => onOpen(d)}>
            <span className="fu-mailfrom"><span data-draft data-bad={d.state === 'failed' || d.state === 'unsure' || undefined}>{STATE[d.state]}</span>{d.to && ` to ${people(d.to).map(nameIn).slice(0, 2).join(', ')}`}</span>
            <span className="fu-mailline"><b>{d.subject || '(no subject)'}</b><span className="fu-mailsnip">{d.error || d.snippet}</span></span>
            <span className="fu-maildate">{d.files.length > 0 && <Line name="attach" size={16} />}{d.state === 'waiting' && d.send_at ? soon(new Date(d.send_at * 1000)) : short(d.updated)}</span>
          </button>
          {d.state === 'draft' && <span className="fu-mailhover"><Tap icon="bin" label="Delete the draft" onPress={() => onDelete(d)} /></span>}
        </li>
      ))}
    </ul>
  );
}
