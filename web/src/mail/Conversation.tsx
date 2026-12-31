// A conversation, oldest message first, as Gmail lays it out: what was read is folded to a line, the newest is open, and
// every message and file can go to Documents, with a category and whose it is.
import {useEffect, useRef, useState} from 'react';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {Dialog, Heading, Content, ButtonGroup, Button} from '@react-spectrum/s2';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post, put, useApi} from '../api';
import {dateTime, plural} from '../format';
import {useEvents} from '../events';
import {navigate} from '../router';
import {ErrorNote, Loading} from '../components/Page';
import {AssignPeople} from '../resources/AssignPeople';
import {Linked} from '../mention/Linked';
import {Line} from '../shell/icons';
import {act, Folder, Message, nameIn, oops, Rule, short, soon, Thread, waited} from './model';
import {Choice, Code, Face, Menu, Tap, When} from './bits';
import {Days} from '../calendar/Days';
import {Attachments, FileIt, Filing} from './Documents';
import {Frame} from './Frame';
import type {Begin} from './Compose';

const LINK = /(https?:\/\/[^\s<>"]+[^\s<>".,;:!?)\]])/g;
/** Plain words, with their links. */
function Words({text}: {text: string}) {
  return <div className="fu-mailwords">{text.split(LINK).map((t, i) => (i % 2 ? <a key={i} href={t} target="_blank" rel="noreferrer noopener">{t}</a> : t))}</div>;
}

const who = (m: Message) => m.from.name || m.from.address || 'Unknown sender';
const list = (l: string[] | undefined, me: Set<string>) => (l || []).map(p => (me.has(/<([^>]+)>\s*$/.exec(p)?.[1]?.toLowerCase() || p.toLowerCase()) ? 'me' : nameIn(p)));

export function MessageCard({m, me, open, onOpen, onBegin, onChange, alone}: {
  m: Message; me: Set<string>; open: boolean; onOpen: (open: boolean) => void; onBegin?: (b: Begin) => void; onChange: () => void; alone?: boolean;
}) {
  let [filing, setFiling] = useState<Filing | null>(null);
  let [about, setAbout] = useState(false);
  let [more, setMore] = useState(false);
  let [older, setOlder] = useState(false);
  let [star, setStar] = useState(m.starred);
  useEffect(() => setStar(m.starred), [m.starred]);
  let to = list(m.to, me).concat(list(m.cc, me));
  let mine = me.has((m.from.address || '').toLowerCase());
  let isDraft = m.places.some(p => p.role === 'drafts');

  let take = async (people?: string[]) => {
    let r = await post<{ref: string}>(`/api/mail/inbox/${m.id}/import`, people ? {people} : {});
    onChange();
    return r.ref;
  };
  let mark = async (important: boolean) => {
    try {
      await put(`/api/mail/inbox/${m.id}/important`, {important});
      ToastQueue.neutral(important ? 'Marked as important' : 'Marked as not important', {timeout: 6000, actionLabel: 'What counts', shouldCloseOnAction: true, onAction: () => navigate('/settings/notifications')});
      onChange();
    } catch (e) {
      oops(e);
    }
  };
  let intoDocuments = () => (m.ref ? Promise.resolve(m.ref) : take()).then(ref => setFiling({ref, people: m.people}), oops);
  let choices: Choice[] = [
    ...(onBegin && !isDraft ? [
      {id: 'reply', label: 'Reply', icon: 'reply' as const, onPick: () => onBegin!({mode: 'reply', about: m.id})},
      {id: 'all', label: 'Reply to all', icon: 'replyall' as const, onPick: () => onBegin!({mode: 'all', about: m.id})},
      {id: 'forward', label: 'Forward', icon: 'forward' as const, onPick: () => onBegin!({mode: 'forward', about: m.id})}
    ] : []),
    {id: 'documents', label: 'Add to documents', icon: 'doc', line: !!onBegin, onPick: intoDocuments},
    m.ref
      ? {id: 'library', label: 'Open in your library', icon: 'library', onPick: () => navigate(`/resource/${m.ref}`)}
      : {id: 'library', label: 'Add to your library', icon: 'library', onPick: () => take().then(ref => ToastQueue.positive('It’s in your library.', {timeout: 6000, actionLabel: 'Open', shouldCloseOnAction: true, onAction: () => navigate(`/resource/${ref}`)}), oops)},
    {id: 'people', label: 'Who it’s about', icon: 'people', onPick: () => setAbout(true)},
    ...(mine || isDraft ? [] : [{id: 'important', label: m.important ? 'Not important' : 'Mark as important', icon: 'important' as const, line: true, onPick: () => { mark(!m.important); }}]),
    {id: 'unread', label: 'Mark as unread', icon: 'unread', line: mine || isDraft, onPick: () => act('unread', [m.id], {whole: false}).then(onChange, oops)},
    {id: 'bin', label: 'Move this message to the bin', icon: 'bin', onPick: () => act('trash', [m.id], {whole: false}).then(onChange, oops)}
  ];
  return (
    <article className="fu-mailmsg" data-open={open || undefined} aria-label={`From ${who(m)}, ${m.dated ? dateTime(m.dated) : 'no date'}`}>
      <header>
        <Face name={who(m)} address={m.from.address || ''} />
        <div className="fu-mailwho">
          <button type="button" className="fu-mailfold" aria-expanded={open} disabled={alone} onClick={() => onOpen(!open)}>
            <b>{mine ? 'Me' : who(m)}</b>{open && m.from.name && <span className="fu-mailaddress">{m.from.address}</span>}
            {isDraft && <span className="fu-maildraft">Draft</span>}
          </button>
          {open ? (
            <button type="button" className="fu-mailtoline" aria-expanded={more} title="Who it went to, and when" onClick={() => setMore(!more)}>
              {to.length ? `to ${to.slice(0, 3).join(', ')}${to.length > 3 ? ` and ${to.length - 3} more` : ''}` : 'details'}<Line name="down" size={14} />
            </button>
          ) : <span className="fu-mailpeek">{m.snippet || m.body?.slice(0, 160)}</span>}
        </div>
        <span className="fu-maildate" title={m.dated ? dateTime(m.dated) : ''}>{!!m.attachments?.length && !open && <Line name="attach" size={16} />}{open && m.dated ? <><span className="fu-maillong">{dateTime(m.dated)}</span><span className="fu-mailshort">{short(m.dated)}</span></> : short(m.dated)}</span>
        <Tap icon="star" label={star ? 'Take the star off' : 'Star it'} pressed={star} filled={star} onPress={() => {
          setStar(!star);
          act(star ? 'unstar' : 'star', [m.id], {whole: false}).then(onChange, e => { setStar(star); oops(e); });
        }} />
        {open && onBegin && !isDraft && <span className="fu-mailwide"><Tap icon="reply" label={`Reply to ${who(m)}`} onPress={() => onBegin!({mode: 'reply', about: m.id})} /></span>}
        {open && <Menu icon="dots" label={`More for the message from ${who(m)}`} choices={choices} />}
      </header>
      {open && (
        <div className="fu-mailin">
          {more && (
            <dl className="fu-maildetails">
              <div><dt>From</dt><dd>{m.from.name ? `${m.from.name} <${m.from.address}>` : m.from.address}</dd></div>
              {!!m.to?.length && <div><dt>To</dt><dd>{m.to.join(', ')}</dd></div>}
              {!!m.cc?.length && <div><dt>Cc</dt><dd>{m.cc.join(', ')}</dd></div>}
              {!!m.bcc?.length && <div><dt>Bcc</dt><dd>{m.bcc.join(', ')}</dd></div>}
              {m.dated && <div><dt>Date</dt><dd>{dateTime(m.dated)}</dd></div>}
              {!!m.reasons?.length && <div><dt>{m.ref ? 'In your library' : 'Not in your library'}</dt><dd>{m.reasons.join('; ')}</dd></div>}
            </dl>
          )}
          {m.code && <p className="fu-mailabout"><Code code={m.code} /></p>}
          {m.important && <p className="fu-mailabout"><span className="fu-mailmark"><Line name="important" size={16} /></span><span>Important{m.important_why?.length ? `: ${m.important_why.join('; ')}` : ''}</span></p>}
          {(m.people.length > 0 || m.leave_page || m.leave_address) && (
            <p className="fu-mailabout">
              {m.people.length > 0 && <span>About {m.people.map((p, i) => <span key={p}>{i > 0 && ', '}<a href={`/people/${encodeURIComponent(p)}`} onClick={e => { e.preventDefault(); navigate(`/people/${encodeURIComponent(p)}`); }}>{p}</a></span>)}</span>}
              {m.leave_page
                ? <a href={m.leave_page} target="_blank" rel="noreferrer noopener">Unsubscribe</a>
                : m.leave_address && onBegin && <button type="button" className="fu-link" onClick={() => {
                  let [address, query] = m.leave_address!.replace(/^mailto:/i, '').split('?');
                  onBegin!({mode: 'new', to: decodeURIComponent(address), subject: new URLSearchParams(query || '').get('subject') || 'Unsubscribe', account: m.account || undefined});
                }}>Unsubscribe</button>}
            </p>
          )}
          {m.error ? <p className="fu-mailnote" role="alert">{m.error}</p>
            : m.html || older ? <Frame key={`${m.html}`} id={m.id} title={`The message from ${who(m)}`} fold={m.html && !alone} />
              : (
                <>
                  <Words text={m.body || '(no text)'} />
                  {m.quoted && <button type="button" className="fu-mailquoted" aria-label="Show the older messages it quotes" title="Show the older messages" onClick={() => setOlder(true)}>•••</button>}
                </>
              )}
          <Days target={m.ref} label="Days in this email" />
          <Attachments id={m.id} files={m.attachments || []} people={m.people} onChange={onChange} />
          <Linked of={m.ref || `mail:${m.id}`} />
        </div>
      )}
      <FileIt filing={filing} onClose={() => setFiling(null)} onDone={onChange} />
      <DialogContainer onDismiss={() => setAbout(false)}>
        {about && (
          <Dialog size="M">
            {({close}) => (
              <>
                <Heading slot="title">Who it’s about</Heading>
                <Content><AssignPeople target={m.ref} onAssign={m.ref ? undefined : async people => { await take(people); }} hint="Name someone and the email is on their page." /></Content>
                <ButtonGroup><Button variant="accent" onPress={() => { close(); onChange(); }}>Done</Button></ButtonGroup>
              </>
            )}
          </Dialog>
        )}
      </DialogContainer>
    </article>
  );
}

export type Move = 'archive' | 'trash' | 'spam' | 'inbox' | 'unread' | 'delete';

export function Conversation({id, view, folders, me, onBack, onStep, onDone, onBegin, onChange, onRule, newer, older}: {
  id: number; view: string; folders: Folder[]; me: Set<string>; onBack: () => void; onStep: (by: 1 | -1) => void; onDone: () => void;
  onBegin: (b: Begin) => void; onChange: () => void; onRule: (r: Partial<Rule>) => void; newer: boolean; older: boolean;
}) {
  let res = useApi<Thread>(`/api/mail/inbox/${id}/thread`);
  let [opened, setOpened] = useState<Record<number, boolean>>({});
  let read = useRef<number | null>(null);
  let [filing, setFiling] = useState<Filing | null>(null);
  let head = useRef<HTMLHeadingElement>(null);
  let box = useRef<HTMLDivElement>(null);
  let first = useRef<Set<number> | null>(null);
  let t = res.data;
  let messages = t?.messages.filter(m => !m.gone && (view === 'trash' || view === 'spam' || m.id === id || !m.places.some(p => p.role === 'trash' || p.role === 'junk'))) || [];
  if (t && !first.current) {
    // (what was new when it was opened stays open once it's marked as read)
    first.current = new Set(messages.filter((m, i) => m.unread || m.id === id && i === messages.length - 1 || i === messages.length - 1).map(m => m.id));
  }
  // (one that comes while it's open shows, unfolded, and so does what the person just sent)
  let here = useRef<Set<number> | null>(null);
  if (t) {
    let ids = messages.map(m => m.id);
    let fresh = here.current ? ids.filter(i => !here.current!.has(i)) : [];
    fresh.forEach(i => first.current?.add(i));
    here.current = new Set(ids);
  }
  useEvents(ev => {
    if (ev.type === 'mail.changed' || ev.type === 'mail.taken' || ev.type === 'open') {
      if (!later.current) {
        later.current = setTimeout(() => {
          later.current = null;
          res.reload();
        }, 600);
      }
    }
  });
  let later = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => () => clearTimeout(later.current || undefined), []);
  let changed = () => {
    res.reload();
    onChange();
  };
  useEffect(() => {
    if (t && read.current !== id) {
      read.current = id;
      head.current?.focus({preventScroll: true});
      if (messages.some(m => m.unread)) {
        act('read', [id]).then(onChange, () => {});
      }
      // (a long one opens at the first that's new, or the last)
      if (messages.length > 1) {
        let at = messages.findIndex(m => m.unread);
        let goal = box.current?.querySelectorAll<HTMLElement>('article.fu-mailmsg')[at < 0 ? messages.length - 1 : at];
        if (goal && goal.getBoundingClientRect().bottom > window.innerHeight) {
          goal.scrollIntoView({block: 'start'});
        }
      }
    }
  }, [t]);  // eslint-disable-line react-hooks/exhaustive-deps
  let last = messages.filter(m => !m.places.some(p => p.role === 'drafts')).at(-1);
  let subject = messages.find(m => m.subject)?.subject || '(no subject)';
  let starred = messages.some(m => m.starred);
  let snoozed = messages.map(m => m.snoozed).find(s => s && s * 1000 > Date.now());
  let everyone = new Set([...(last?.to || []), ...(last?.cc || [])].map(p => (/<([^>]+)>\s*$/.exec(p)?.[1] || p).toLowerCase()).filter(a => !me.has(a)));

  let go = async (what: Move | 'move' | 'snooze' | 'unsnooze' | 'mute' | 'unmute', more: {to?: string; until?: number} = {}) => {
    try {
      await act(what, [id], more);
      onChange();
      if (what === 'unsnooze' || what === 'unmute') {
        res.reload();
      } else if (what === 'unread') {
        onBack();
      } else {
        onDone();
      }
    } catch (e) {
      oops(e);
    }
  };
  // the page's keys, while a conversation is open
  let doing = useRef<(k: string) => boolean>(() => false);
  doing.current = k => {
    let run: Record<string, (() => void) | undefined> = {
      e: view === 'trash' || view === 'spam' ? () => go('inbox') : () => go('archive'), '#': () => go(view === 'trash' ? 'delete' : 'trash'), Delete: () => go(view === 'trash' ? 'delete' : 'trash'), '!': () => go('spam'), U: () => go('unread'), u: onBack, Escape: onBack,
      r: last && (() => onBegin({mode: 'reply', about: last!.id})), a: last && (() => onBegin({mode: 'all', about: last!.id})), f: last && (() => onBegin({mode: 'forward', about: last!.id})),
      j: older ? () => onStep(1) : undefined, k: newer ? () => onStep(-1) : undefined, n: undefined,
      m: () => go(muted ? 'unmute' : 'mute'),
      s: last && (() => act(starred ? 'unstar' : 'star', [last!.id], {whole: false}).then(changed, oops)),
      z: () => document.querySelector<HTMLElement>('.fu-mailconv [data-menu="Snooze"]')?.click()
    };
    run[k]?.();
    return !!run[k];
  };
  useEffect(() => {
    let key = (e: Event) => {
      if (doing.current((e as CustomEvent<string>).detail)) {
        e.preventDefault();
      }
    };
    window.addEventListener('fu-mail-key', key);
    return () => window.removeEventListener('fu-mail-key', key);
  }, []);

  let muted = messages.some(m => m.muted);
  // (the last word is the person's own, and they asked to be told when nobody answers it)
  let asked = messages.filter(m => !m.bulk).at(-1);
  let nudge = asked && asked.nudge ? asked : null;
  let them = messages.filter(m => m.from.address && !me.has(m.from.address.toLowerCase())).at(-1);
  let block = async () => {
    try {
      await post('/api/mail/rules', {q: `from:${them!.from.address}`, put: 'spam'});
      await act('spam', [id]);
      onChange();
      onDone();
      ToastQueue.neutral(`What ${them!.from.address} sends goes to spam from now on.`, {timeout: 8000, actionLabel: 'Your rules', shouldCloseOnAction: true, onAction: () => onRule({})});
    } catch (e) {
      oops(e);
    }
  };
  let more: Choice[] = [
    {id: 'mute', label: muted ? 'Unmute' : 'Mute', note: 'm', icon: 'bell', onPick: () => { go(muted ? 'unmute' : 'mute'); }},
    ...(them ? [
      {id: 'rule', label: 'Make a rule for email like this', icon: 'automate' as const, onPick: () => onRule({q: `from:${them!.from.address}`})},
      {id: 'block', label: `Block ${them.from.name || them.from.address}`, icon: 'shield' as const, line: true, onPick: () => { block(); }}
    ] : [])
  ];
  let own = folders.filter(f => f.account === last?.account && (!f.role || f.role === 'inbox'));
  return (
    <section className="fu-mailconv" aria-labelledby="fu-mail-subject">
      <div className="fu-mailbar" role="toolbar" aria-label="This conversation">
        <Tap icon="back" label="Back to the list" hint="u" onPress={onBack} />
        {view === 'trash' || view === 'spam'
          ? <Tap icon="inbox" label="Move to the inbox" hint="e" onPress={() => go('inbox')} />
          : <Tap icon="archive" label="Archive" hint="e" onPress={() => go('archive')} />}
        {view !== 'spam' && view !== 'sent' && <Tap icon="spam" label="It’s spam" hint="!" onPress={() => go('spam')} />}
        {view === 'trash' ? <Tap icon="bin" label="Delete for good" hint="#" onPress={() => go('delete')} /> : <Tap icon="bin" label="Move to the bin" hint="#" onPress={() => go('trash')} />}
        <Tap icon="unread" label="Mark as unread" hint="Shift+U" onPress={() => go('unread')} />
        <When icon="clock" label="Snooze" hint="z" start onPick={at => go('snooze', {until: at.getTime() / 1000})} back={snoozed ? () => go('unsnooze') : undefined} />
        {own.length > 0 && <Menu icon="folder" label="Move to a folder" start choices={own.map(f => ({id: f.name, label: f.role === 'inbox' ? 'Inbox' : f.shown, icon: f.role === 'inbox' ? 'inbox' : 'folder', onPick: () => go('move', {to: f.name})}))} />}
        <Menu icon="dots" label="More for this conversation" choices={more} />
        <span className="fu-mailend">
          <Tap icon="prev" label="Newer" hint="k" disabled={!newer} onPress={() => onStep(-1)} />
          <Tap icon="next" label="Older" hint="j" disabled={!older} onPress={() => onStep(1)} />
        </span>
      </div>
      <div className="fu-mailread" ref={box}>
        <ErrorNote error={res.error} onRetry={res.reload} />
        {!t ? !res.error && <Loading label="Opening it" /> : (
          <>
            <div className="fu-mailsubject">
              <h1 id="fu-mail-subject" ref={head} tabIndex={-1}>{subject}</h1>
              {snoozed && <span className="fu-chip"><Line name="clock" size={16} />{`Back ${soon(new Date(snoozed * 1000))}`}</span>}
              {muted && <span className="fu-chip"><Line name="bell" size={16} />Muted: answers skip your inbox</span>}
              {nudge && <span className="fu-chip"><Line name="clock" size={16} />{nudge.nudge! * 1000 <= Date.now() ? waited(nudge.dated || nudge.nudge!) : `Back ${soon(new Date(nudge.nudge! * 1000))} if nobody answers`}
                <button type="button" className="fu-link" onClick={() => act('unsnooze', [nudge.id], {whole: false}).then(changed, oops)}>Don’t remind me</button></span>}
              {messages.length > 3 && <button type="button" className="fu-link" onClick={() => {
                let all = messages.every(m => opened[m.id] ?? first.current?.has(m.id));
                setOpened(Object.fromEntries(messages.map(m => [m.id, !all])));
              }}>{messages.every(m => opened[m.id] ?? first.current?.has(m.id)) ? 'Fold them all' : `Open all ${plural(messages.length, 'message')}`}</button>}
            </div>
            {messages.map(m => (
              <MessageCard key={m.id} m={m} me={me} alone={messages.length === 1} open={messages.length === 1 || (opened[m.id] ?? !!first.current?.has(m.id))}
                onOpen={o => (o && m.places.some(p => p.role === 'drafts') ? onBegin({mode: 'draft', about: m.id}) : setOpened(x => ({...x, [m.id]: o})))} onBegin={onBegin} onChange={changed} />
            ))}
            {t.total > t.messages.length && <p className="fu-muted">{`Showing ${t.messages.length} of ${t.total} messages.`}</p>}
            {last && (
              <div className="fu-mailanswer">
                <button type="button" className="fu-btn" onClick={() => onBegin({mode: 'reply', about: last!.id})}><Line name="reply" size={18} />Reply</button>
                {everyone.size > 0 && <button type="button" className="fu-btn" onClick={() => onBegin({mode: 'all', about: last!.id})}><Line name="replyall" size={18} />Reply to all</button>}
                <button type="button" className="fu-btn" onClick={() => onBegin({mode: 'forward', about: last!.id})}><Line name="forward" size={18} />Forward</button>
                <button type="button" className="fu-btn" onClick={() => (last!.ref ? Promise.resolve({ref: last!.ref}) : post<{ref: string}>(`/api/mail/inbox/${last!.id}/import`, {})).then(r => setFiling({ref: r.ref, people: last!.people}), oops)}><Line name="doc" size={18} />Add to documents</button>
              </div>
            )}
            <FileIt filing={filing} onClose={() => setFiling(null)} onDone={changed} />
          </>
        )}
      </div>
    </section>
  );
}
