// /contacts/books - the accounts contacts are kept in step with, each one's address books, and where new contacts go
// (ADR-203). Accounts are shared with calendars (`dav/Connect.tsx`).
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content, Dialog, DialogContainer, Heading} from '@react-spectrum/s2/Dialog';
import {post, put} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {Connect, disconnect} from '../dav/Connect';
import {ago, plural} from '../format';
import {Act, List, PlacePage, Row, State} from '../place/parts';
import {Btn} from '../ui/fusion';
import {Book, useBooks} from './contactBook';
import {oops, told} from './paperwork';
import './catchup.css';
import './papers.css';
import './contacts.css';

export default function AddressBooks() {
  let res = useBooks();
  let [adding, setAdding] = useState(false);
  let [busy, setBusy] = useState(false);
  let [leaving, setLeaving] = useState<{id: string; name: string; user: string} | null>(null);
  let d = res.data;
  let change = (b: Book, what: object, said: (n: number) => string) =>
    void put<{brought: number}>(`/api/contacts/books/${encodeURIComponent(b.id)}`, what).then(r => { told(said(r.brought)); res.reload(); }, oops);
  let now = async () => {
    setBusy(true);
    try {
      let r = await post<{sent: number; came: number; went: number; books: Book[]}>('/api/contacts/sync', {});
      let wrong = r.books.find(b => b.used && b.error);
      if (wrong) {
        oops(new Error(`“${wrong.name}” isn’t in step: ${wrong.error}`));
      } else {
        told(r.sent || r.came || r.went ? `In step: ${[r.came && `${r.came} came in`, r.sent && `${r.sent} went out`, r.went && `${r.went} deleted`].filter(Boolean).join(', ')}.` : 'In step. Nothing had changed.');
      }
    } catch (e) {
      oops(e);
    } finally {
      setBusy(false);
      res.reload();
    }
  };
  let row = (b: Book) => (
    <Row key={b.id} title={b.name}
      meta={[plural(b.contacts || 0, 'contact'), !b.writable && 'read only', b.used && b.checked ? `looked at ${ago(b.checked)}` : '', b.used && b.waiting ? `${b.waiting} waiting to go out` : ''].filter(Boolean).join(' · ')}
      tags={b.main ? ['New contacts go here'] : undefined}
      end={<div className="fu-detacts fu-bookacts">
        {b.used && b.error && <State tone="bad">Not in step</State>}
        {!b.main && b.used && b.writable && <Btn small label={`Put new contacts in ${b.name}`} onPress={() => change(b, {main: true}, () => `New contacts go in “${b.name}”.`)}>Put new ones here</Btn>}
        <Btn small label={b.used ? `Turn off ${b.name}` : `Turn on ${b.name}`} onPress={() => change(b, {used: !b.used}, () => b.used ? `“${b.name}” is off. Its contacts are still on the server.` : `“${b.name}” is on. Its contacts are coming in.`)}>{b.used ? 'Turn off' : 'Turn on'}</Btn>
      </div>} />
  );
  let main = d?.books.find(b => b.main && b.id !== 'own');
  let leave = (a: {id: string; name: string}, keep: boolean) => {
    setLeaving(null);
    void disconnect(a.id, 'contacts', keep).then(() => {
      told(keep ? `${a.name} is disconnected. Its contacts stay in Fusion.` : `${a.name} is disconnected, and its contacts are out of Fusion.`);
      res.reload();
    }, oops);
  };
  return (
    <PlacePage title="Address books" lead="Keep contacts in step with your phone and other computers, both ways. What you change here changes there." actions={<>
      <Act main icon="add" onPress={() => setAdding(true)}>Connect an address book</Act>
      {!!d?.accounts.length && <Act disabled={busy} onPress={() => void now()}>{busy ? 'Looking…' : 'Look for changes now'}</Act>}
      <Act icon="back" href="/contacts">Contacts</Act>
    </>}>
      <ErrorNote error={res.error} onRetry={res.reload} />
      {!d && !res.error && <Loading label="Reading your address books" />}
      {d && !d.accounts.length && <List empty={<p>None connected. Your contacts are in Fusion only. Connect iCloud, Google, Fastmail or your own server, and they’re on your phone too.</p>} />}
      {d?.accounts.map(a => (
        <section key={a.id} aria-label={`${a.name}, ${a.user}`}>
          <List title={`${a.name} · ${a.user}`} empty={d.books.some(b => b.account === a.id) ? undefined : <p>No address books there yet.</p>}>{d.books.filter(b => b.account === a.id).map(row)}</List>
          {(a.error || d.books.find(b => b.account === a.id && b.used && b.error)?.error) && <p className="fu-contactwrong" role="status">{a.error || d.books.find(b => b.account === a.id && b.used && b.error)!.error}</p>}
          <div className="fu-detacts"><Btn small label={`Disconnect ${a.name}, ${a.user}`} onPress={() => setLeaving(a)}>Disconnect</Btn></div>
        </section>
      ))}
      {main && !!d?.only_here && <p className="fu-contactwrong">{`${plural(d.only_here, 'contact')} ${d.only_here === 1 ? 'is' : 'are'} only in Fusion. `}<button type="button" className="fu-link" onClick={() => change(main!, {bring: true}, n => n ? `${plural(n, 'contact')} on the way to “${main!.name}”.` : 'They’re all there already.')}>{`Put them in “${main.name}” too`}</button></p>}
      <DialogContainer onDismiss={() => setAdding(false)}>{adding && (
        <Dialog size="M" isDismissible>{({close}) => <>
          <Heading slot="title">Connect an address book</Heading>
          <Content><Connect service="contacts" back="/contacts/books" onDone={() => {
            close();
            res.reload();
            void now();
          }} /></Content>
        </>}</Dialog>
      )}</DialogContainer>
      <DialogContainer onDismiss={() => setLeaving(null)}>{leaving && (
        <Dialog size="S">{() => <>
          <Heading slot="title">{`Disconnect ${leaving!.name}?`}</Heading>
          <Content>{`The contacts of ${leaving!.user} stay as they are at ${leaving!.name}. Keep them in Fusion too, or take them out?`}</Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={() => setLeaving(null)}>Cancel</Button>
            <Button variant="negative" onPress={() => leave(leaving!, false)}>Take them out</Button>
            <Button variant="accent" onPress={() => leave(leaving!, true)}>Keep them</Button>
          </ButtonGroup>
        </>}</Dialog>
      )}</DialogContainer>
    </PlacePage>
  );
}
