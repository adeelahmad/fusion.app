// /inbox - the email the watched accounts took (ADR-122). Relevant mail (a PDF, a document, a recording, a video or
// a photo attached, or someone or something you know in it) is part of your library; the rest is held back: shown
// dimmed (or hidden), readable here, and taken in only when you say so. Opening a message shows it like a document
// and lets you assign it to one or more people, so it's listed on their page under Resources.
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post, qs, useApi} from '../api';
import {dateTime, plural, size} from '../format';
import {navigate} from '../router';
import {Empty, ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';
import {AssignPeople} from '../resources/AssignPeople';
import './inbox.css';

type Show = 'relevant' | 'all' | 'held';

interface Attachment {name: string; mime: string; size: number; meaningful: boolean}
export interface InboxItem {
  id: number;
  account: string | null;
  subject: string | null;
  from: {address: string | null; name: string | null};
  dated: number | null;
  attachments: Attachment[] | null;
  bulk: boolean;
  relevant: boolean;
  reasons: string[] | null;
  resource_id: number | null;
  ref: string | null;
  people: string[];
  thread: number | null;
  in_thread: number;
}
interface ThreadMessage extends InboxItem {this: boolean; to?: string[]; body?: string; quoted?: boolean; error?: string}
interface ThreadOf {thread: number; total: number; people: string[]; messages: ThreadMessage[]}
interface InboxPage {total: number; relevant: number; held: number; items: InboxItem[]}
interface Message extends InboxItem {
  message: {subject?: string | null; from?: string[]; to?: string[]; cc?: string[]; date?: string | null; body?: string;
    cut?: boolean; error?: string};
}

const PER = 50;

function sender(m: InboxItem) {
  return m.from.name || m.from.address || 'Unknown sender';
}

function heldBack(m: InboxItem) {
  return !m.relevant && m.resource_id == null;
}

export default function InboxPage() {
  let params = new URLSearchParams(window.location.search);
  let [show, setShow] = useState<Show>((params.get('show') as Show) || 'relevant');
  let [q, setQ] = useState(params.get('q') || '');
  let [page, setPage] = useState(0);
  let [open, setOpen] = useState<number | null>(Number(params.get('id')) || null);
  let res = useApi<InboxPage>(`/api/mail/inbox${qs({show, q: q || null, threads: 1, offset: page * PER, limit: PER})}`);
  useEffect(() => setPage(0), [show, q]);
  let d = res.data;
  return (
    <Page width="full">
      <PageHeader title="Inbox"
        description={d
          ? `${plural(d.relevant, 'email')} in your library, ${plural(d.held, 'email')} held back. Email comes in when it has a PDF, a document, a recording, a video or a photo attached, or someone or something you know in it.`
          : 'Email worth keeping, and the rest held back.'}
        actions={
          <SegmentedControl aria-label="Show" selectedKey={show} onSelectionChange={k => setShow(k as Show)}>
            <SegmentedControlItem id="relevant">Relevant</SegmentedControlItem>
            <SegmentedControlItem id="all">All (held back dimmed)</SegmentedControlItem>
            <SegmentedControlItem id="held">Held back</SegmentedControlItem>
          </SegmentedControl>
        } />
      <ErrorNote error={res.error} onRetry={res.reload} />
      <div className="fu-inbox">
        <Section label="Messages" flush>
          <div role="search" className={style({paddingBottom: 8})}>
            <SearchField aria-label="Look in subjects and senders" placeholder="Subject or sender" value={q} onChange={setQ}
              styles={style({width: 'full'})} />
          </div>
          {!d ? <Loading /> : d.items.length === 0 ? (
            <Empty title={show === 'held' ? 'Nothing held back' : 'No email yet'}>
              {show === 'held' ? 'Every email so far was worth keeping.'
                : 'Add an email account in Settings › Connected apps and new mail shows here as it comes.'}
            </Empty>
          ) : (
            <ul className="fu-inbox-list" aria-label="Conversations, newest first">
              {d.items.map(m => (
                <li key={m.id}>
                  <button type="button" className="fu-inbox-row" data-held={heldBack(m) || undefined}
                    aria-current={open === m.id || undefined} onClick={() => setOpen(m.id)}>
                    <span className="fu-inbox-from">{sender(m)}</span>
                    <span className="fu-inbox-date">{m.dated ? dateTime(m.dated) : ''}</span>
                    <span className="fu-inbox-subject">
                      {m.subject || '(no subject)'}
                      {m.in_thread > 1 && <span className="fu-inbox-count">{` · ${plural(m.in_thread, 'message')}`}</span>}
                    </span>
                    <span className="fu-inbox-why">
                      {heldBack(m) ? 'Held back: ' : ''}
                      {(m.reasons || []).join('; ')}
                      {m.people.length > 0 ? ` · about ${m.people.join(', ')}` : ''}
                    </span>
                  </button>
                </li>
              ))}
            </ul>
          )}
          {d && d.total > PER && (
            <div className={style({display: 'flex', gap: 8, alignItems: 'center', paddingTop: 8})}>
              <Button variant="secondary" isDisabled={page === 0} onPress={() => setPage(page - 1)}>Newer</Button>
              <Text>{`${page * PER + 1}–${Math.min(d.total, (page + 1) * PER)} of ${d.total}`}</Text>
              <Button variant="secondary" isDisabled={(page + 1) * PER >= d.total} onPress={() => setPage(page + 1)}>Older</Button>
            </div>
          )}
        </Section>
        <div className="fu-inbox-reader">
          {open ? <Reader key={open} id={open} onChange={res.reload} onOpen={setOpen} /> : (
            <Empty title="Pick a message">It opens here, like a document. Assign it to people so it’s on their page.</Empty>
          )}
        </div>
      </div>
    </Page>
  );
}

export function Reader({id, onChange, inLibrary, onOpen}: {id: number; onChange: () => void; inLibrary?: boolean; onOpen?: (id: number) => void}) {
  let res = useApi<Message>(`/api/mail/inbox/${id}`);
  let [busy, setBusy] = useState(false);
  if (res.error) {
    return <ErrorNote error={res.error} onRetry={res.reload} />;
  }
  let m = res.data;
  if (!m) {
    return <Loading />;
  }
  let take = async (people?: string[]) => {
    let r = await post<Message>(`/api/mail/inbox/${id}/import`, people ? {people} : {});
    res.reload();
    onChange();
    return r;
  };
  let takeIn = async () => {
    setBusy(true);
    try {
      await take();
      ToastQueue.positive('Taken in: it’s in your library and search now', {timeout: 4000});
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  let msg = m.message;
  let held = heldBack(m);
  return (
    <article aria-labelledby={inLibrary ? undefined : 'fu-inbox-title'} aria-label={inLibrary ? 'The email' : undefined} className="fu-inbox-doc">
      {!inLibrary && <h2 id="fu-inbox-title" className={style({font: 'heading', margin: 0})}>{msg.subject || m.subject || '(no subject)'}</h2>}
      <dl className="fu-meta-grid">
        <div><dt>From</dt><dd>{(msg.from || []).join(', ') || sender(m)}</dd></div>
        {msg.to && msg.to.length > 0 && <div><dt>To</dt><dd>{msg.to.join(', ')}</dd></div>}
        {msg.cc && msg.cc.length > 0 && <div><dt>Cc</dt><dd>{msg.cc.join(', ')}</dd></div>}
        {m.dated && <div><dt>Date</dt><dd>{dateTime(m.dated)}</dd></div>}
        <div><dt>{held ? 'Held back' : 'Taken in'}</dt><dd>{(m.reasons || []).join('; ')}</dd></div>
      </dl>
      <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
        {m.ref ? (
          !inLibrary && <Button variant="secondary" onPress={() => navigate(`/resource/${m.ref}`)}>Open in your library</Button>
        ) : (
          <Button variant="accent" isPending={busy} onPress={takeIn}>Take it in</Button>
        )}
      </div>
      <Section title="People" description="Who it’s about. Assigning a held-back email takes it in first.">
        <AssignPeople target={m.ref} onAssign={m.ref ? undefined : async people => { await take(people); }}
          hint={held ? 'Held back: assign it to someone and it comes into your library.' : undefined} />
      </Section>
      {m.attachments && m.attachments.length > 0 && (
        <Section title={`Attachments (${m.attachments.length})`}
          description={m.ref ? 'Each becomes a file of its own in your library, of the kinds the account takes.' : 'They come in with the email.'}>
          <ul className="fu-hits">
            {m.attachments.map((a, i) => (
              <li key={i} className="fu-hit" style={{gridTemplateColumns: '1fr auto'}}>
                <span>{a.name}{a.meaningful ? '' : ' (not counted)'}</span>
                <span className="fu-muted">{`${a.mime} · ${size(a.size)}`}</span>
              </li>
            ))}
          </ul>
        </Section>
      )}
      {m.in_thread > 1 && <Conversation id={id} count={m.in_thread} onOpen={onOpen} />}
      <Section title={m.in_thread > 1 ? 'This message, whole' : 'Message'}>
        {msg.error ? <Text>{msg.error}</Text> : (
          <div className="fu-inbox-body">{msg.body || '(no text)'}{msg.cut ? '\n\n… the rest is in the file.' : ''}</div>
        )}
      </Section>
    </article>
  );
}

// The whole conversation, oldest first, held-back messages too: each folds open to what its sender wrote, without the
// older messages it quotes. This message and the newest one start open.
function Conversation({id, count, onOpen}: {id: number; count: number; onOpen?: (id: number) => void}) {
  let res = useApi<ThreadOf>(`/api/mail/inbox/${id}/thread`);
  let t = res.data;
  let go = (m: ThreadMessage) => onOpen ? onOpen(m.id) : navigate(m.ref ? `/resource/${m.ref}` : `/inbox?show=all&id=${m.id}`);
  return (
    <Section title={`Conversation (${plural(count, 'message')})`}
      description={t && t.people.length > 0 ? `Between ${t.people.slice(0, 6).join(', ')}${t.people.length > 6 ? ` and ${t.people.length - 6} more` : ''}` : undefined}>
      <ErrorNote error={res.error} onRetry={res.reload} />
      {!t ? !res.error && <Loading /> : (
        <ol className="fu-thread">
          {t.messages.map((m, i) => (
            <li key={m.id}>
              <details open={m.this || i === t!.messages.length - 1}>
                <summary>
                  <span className="fu-thread-from">{sender(m)}{m.this ? ' (this message)' : ''}</span>
                  <span className="fu-inbox-date">{m.dated ? dateTime(m.dated) : ''}</span>
                  <span className="fu-thread-start">{(m.body || m.error || '').slice(0, 140)}</span>
                </summary>
                <div className="fu-inbox-body">{m.error || m.body || '(no text)'}</div>
                {(heldBack(m) || !m.this) && (
                  <div className="fu-thread-foot">
                    {heldBack(m) && <span className="fu-muted">Held back</span>}
                    {!m.this && <Button size="S" variant="secondary" onPress={() => go(m)} aria-label={`Open the message from ${sender(m)}`}>Open</Button>}
                  </div>
                )}
              </details>
            </li>
          ))}
        </ol>
      )}
      {t && t.total > t.messages.length + 10 && <Text>{`Showing the first ${t.messages.length} of ${t.total}.`}</Text>}
    </Section>
  );
}
