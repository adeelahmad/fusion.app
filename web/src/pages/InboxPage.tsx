// An email inside another page (its resource's page, ADR-122): the conversation it's in as the mail page shows it
// (mail/Conversation), this message open, with who it's about under it.
import {useState} from 'react';
import {useApi} from '../api';
import {ErrorNote, Loading, Section} from '../components/Page';
import {navigate} from '../router';
import {AssignPeople} from '../resources/AssignPeople';
import {MessageCard} from '../mail/Conversation';
import type {MailAccount, Message, Thread} from '../mail/model';
import '../mail/mail.css';

export type InboxItem = Pick<Message, 'id' | 'ref' | 'subject'>;

export function Reader({id, onChange}: {id: number; onChange: () => void; inLibrary?: boolean}) {
  let res = useApi<Thread>(`/api/mail/inbox/${id}/thread`);
  let accounts = useApi<{accounts: MailAccount[]}>('/api/mail');
  let [opened, setOpened] = useState<Record<number, boolean>>({});
  let t = res.data;
  if (!t) {
    return res.error ? <ErrorNote error={res.error} onRetry={res.reload} /> : <Loading />;
  }
  let me = new Set((accounts.data?.accounts || []).map(a => a.user.toLowerCase()));
  let changed = () => {
    res.reload();
    onChange();
  };
  let self = t.messages.find(m => m.id === id);
  let href = `/inbox?view=anywhere&id=${id}`;
  return (
    <div className="fu-mailinside">
      {t.messages.map(m => (
        <MessageCard key={m.id} m={m} me={me} alone={t!.messages.length === 1} open={opened[m.id] ?? m.id === id} onOpen={o => setOpened(x => ({...x, [m.id]: o}))} onChange={changed} />
      ))}
      <p><a className="fu-link" href={href} onClick={e => { e.preventDefault(); navigate(href); }}>Answer it in Email</a></p>
      <Section title="People" description="Who it’s about: it’s on their page.">
        <AssignPeople target={self?.ref || null} />
      </Section>
    </div>
  );
}
