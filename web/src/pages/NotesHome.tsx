// The Notes place: /notes (start writing, today's note, what you wrote last, all of them), /notes/templates (Fusion's and
// your own) and /notes/trash.
import {useEffect, useState} from 'react';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {del, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {ago, plural} from '../format';
import {change, failed, newCanvas, newNote, type Note, putBack, type Templates, today} from '../notes/model';
import {Face, NoteTree, useNotes} from '../notes/Tree';
import {NotesList} from './NotesList';
import {Act, List, PlacePage, Row} from '../place/parts';
import {navigate} from '../router';
import {go} from '../shell/Shell';
import {useIntent} from '../spotlight/intent';

export default function NotesHome({what}: {what: 'notes' | 'all' | 'templates' | 'trash'}) {
  return what === 'all' ? <NotesList /> : what === 'templates' ? <TemplatesPage /> : what === 'trash' ? <TrashPage /> : <Front />;
}

function Front() {
  useIntent(['new-note', 'today'], i => void (i.do === 'today' ? today() : newNote()));
  let res = useNotes();
  let own = useApi<Templates>('/api/my-notes/templates');
  let [typed, setTyped] = useState('');
  let [q, setQ] = useState('');
  useEffect(() => {
    let t = setTimeout(() => setQ(typed.trim()), 150);
    return () => clearTimeout(t);
  }, [typed]);
  let found = useApi<{items: (Note & {where: string})[]}>(q ? `/api/my-notes/find?q=${encodeURIComponent(q)}` : null);
  let inside = useApi<{results: {ref: string; title: string; href: string; description?: string; snippet?: string}[]}>(q.length > 1 ? `/api/search/all?q=${encodeURIComponent(q)}&type=document&per=8&quiet=1` : null);
  let d = res.data;
  let starts = [...(own.data?.own || []).map(t => ({id: t.ref, title: t.title, icon: t.icon, about: 'Your template'})), ...(own.data?.built_in || [])].slice(0, 6);
  let names = new Set(found.data?.items.map(n => n.ref));
  return (
    <PlacePage title="Notes" lead="Write anything. Type @ to link a person, a file, an email or another note." actions={<>
      <Act icon="calendar" onPress={() => void today()}>Today</Act>
      <Act icon="pen" onPress={() => void newCanvas()}>New canvas</Act>
      <Act icon="add" main onPress={() => void newNote()}>New note</Act>
    </>}>
      <ErrorNote error={res.error} onRetry={res.reload} />
      {!d && !res.error && <Loading />}
      {!!d?.count && <input type="search" className="fu-input fu-notefind" aria-label="Find a note" placeholder="Find a note" value={typed} onChange={e => setTyped(e.target.value)} />}
      {q ? (
        <>
          <List title="Called that" empty={found.data && !found.data.items.length ? <p>No note is called that.</p> : undefined}>
            {(found.data?.items || []).map(n => <Row key={n.ref} lead={<Face n={n} size={22} />} title={n.title} href={n.href} meta={[n.where, `changed ${ago(n.changed)}`].filter(Boolean).join(', ')} />)}
          </List>
          {!!inside.data?.results.some(r => !names.has(r.ref)) && <List title="With those words inside" note="notes and documents">
            {inside.data.results.filter(r => !names.has(r.ref)).map(r => <Row key={r.ref} icon="doc" title={r.title.replace(/\.md$/, '')} href={r.href} meta={r.snippet?.replace(/<[^>]*>/g, '') || r.description} />)}
          </List>}
        </>
      ) : d && (
        <>
          {!!d.recent.length && (
            <section className="fu-placelist"><div className="fu-placelisthead"><h2>Changed last</h2><a className="fu-link" href="/notes/all" onClick={e => go(e, '/notes/all')}>{`All ${plural(d.count, 'note')}`}</a></div>
              <ul className="fu-notecards">{d.recent.slice(0, 8).map(n => <li key={n.ref}><a href={n.href} onClick={e => go(e, n.href)}><Face n={n} size={28} /><b>{n.title}</b><span>{ago(n.changed)}</span></a></li>)}</ul>
            </section>
          )}
          <section className="fu-placelist"><div className="fu-placelisthead"><h2>Start from</h2><a className="fu-link" href="/notes/templates" onClick={e => go(e, '/notes/templates')}>All templates</a></div>
            <ul className="fu-notecards" data-small>{starts.map(t => <li key={t.id}><button type="button" onClick={() => void newNote({template: t.id, title: 'about' in t && t.about !== 'Your template' ? t.title : ''})}><Face n={{icon: t.icon, folder: false}} size={24} /><b>{t.title}</b><span>{t.about}</span></button></li>)}</ul>
          </section>
          {d.count > 0 ? <NoteTree whole /> : (
            <div className="fu-placeempty fu-notesnone"><p>Nothing here yet. Write your first note, or bring in the ones you have in Notion, Apple Notes, Trilium or Obsidian.</p>
              <Act icon="add" main onPress={() => void newNote()}>New note</Act> <Act icon="go" href="/capture/notes">Bring notes in</Act></div>
          )}
        </>
      )}
    </PlacePage>
  );
}

function TemplatesPage() {
  let res = useNotes<Templates>('/api/my-notes/templates');
  return (
    <PlacePage title="Templates" lead="A note that starts with its headings and lists in place. Any note of yours can be one: open its menu and choose Use as a template.">
      <ErrorNote error={res.error} onRetry={res.reload} />
      {!res.data && !res.error && <Loading />}
      {res.data && (
        <>
          <List title="Yours" empty={res.data.own.length ? undefined : <p>None yet.</p>}>
            {res.data.own.map(t => <Row key={t.ref} lead={<Face n={t} size={22} />} title={t.title} href={t.href} meta={t.template === 'day' ? 'Starts each day’s note' : undefined} end={<>
              <Act main onPress={() => void newNote({template: t.ref})}>Use it</Act>
              <Act onPress={() => void change(t.ref, {template: t.template === 'day' ? 'page' : 'day'})}>{t.template === 'day' ? 'Not for each day' : 'For each day’s note'}</Act>
              <Act onPress={() => void change(t.ref, {template: ''})}>Take out</Act></>} />)}
          </List>
          <List title="From Fusion">
            {res.data.built_in.map(t => <Row key={t.id} lead={<Face n={{icon: t.icon, folder: false}} size={22} />} title={t.title} meta={t.about} end={<Act main onPress={() => void newNote({template: t.id, title: t.title})}>Use it</Act>} />)}
          </List>
        </>
      )}
    </PlacePage>
  );
}

function TrashPage() {
  let res = useNotes<{notes: Note[]}>('/api/my-notes/trash');
  let [asked, setAsked] = useState<Note | 'all' | null>(null);
  let list = res.data?.notes || [];
  let forGood = async () => {
    try {
      await del(asked === 'all' ? '/api/my-notes/trash' : `/api/my-notes/${(asked as Note).ref}?for_good=1`);
      ToastQueue.positive('Deleted', {timeout: 3000});
      res.reload();
    } catch (e) {
      failed(e);
    }
  };
  return (
    <PlacePage title="Trash" lead="Notes are deleted for good 30 days after you put them here." actions={list.length ? <Act onPress={() => setAsked('all')}>Empty the trash</Act> : undefined}>
      <ErrorNote error={res.error} onRetry={res.reload} />
      {!res.data && !res.error && <Loading />}
      {res.data && <List title={plural(list.length, 'note')} empty={list.length ? undefined : <p>The trash is empty.</p>}>
        {list.map(n => <Row key={n.ref} lead={<Face n={n} size={22} />} title={n.title} href={n.href} meta={n.trashed ? `Put here ${ago(n.trashed)}` : ''} end={<>
          <Act main onPress={() => void putBack(n.ref).then(ok => ok && navigate(n.href))}>Put back</Act>
          <Act onPress={() => setAsked(n)}>Delete for good</Act></>} />)}
      </List>}
      <DialogContainer onDismiss={() => setAsked(null)}>
        {asked && <AlertDialog variant="destructive" title={asked === 'all' ? 'Empty the trash?' : `Delete “${asked.title}” for good?`} primaryActionLabel="Delete" cancelLabel="Cancel" onPrimaryAction={() => void forGood()}>
          {asked === 'all' ? `${plural(list.length, 'note')} and their older versions go. They can’t be brought back.` : 'Its older versions go too. It can’t be brought back.'}
        </AlertDialog>}
      </DialogContainer>
    </PlacePage>
  );
}
