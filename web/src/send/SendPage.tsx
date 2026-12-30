// Sent to Fusion (ADR-152). /send lists what other apps sent and where it is now, and says where to send from.
// /send?id= is one of them, with the note, people, tags and collection to put on it (Send to Fusion with a note).
// /send?url=&title=&text= is something new: the bookmark's and a phone browser's share. It's sent only when you press Send.
import {FormEvent, useEffect, useId, useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {del, post, put, qs, useApi} from '../api';
import {useLocation, navigate} from '../router';
import {ErrorNote, Loading} from '../components/Page';
import {Act, Fold, List, PlacePage, Row, State} from '../place/parts';
import {Btn} from '../ui/fusion';
import './send.css';

interface With {note: string; people: string[]; tags: string[]; collection: string}
interface Sent extends With {
  id: string; name: string; at: number; by: string; state: 'waiting' | 'reading' | 'done' | 'failed'; hold: boolean; error: string;
  url: string; text: string; files: {name: string; folder: boolean}[];
  items: {name: string; ref: string; href: string | null}[]; total: number; ready: number;
}
interface Choices {people: string[]; tags: string[]; collections: string[]}

const EMPTY: With = {note: '', people: [], tags: [], collection: ''};
const same = (a: string, b: string) => a.toLocaleLowerCase() === b.toLocaleLowerCase();

/** Several names: the ones picked, and a box to add another (Enter or a comma), with what there is already to pick from. */
function Names({label, one, value, onChange, known}: {label: string; one: string; value: string[]; onChange: (v: string[]) => void; known: string[]}) {
  let id = useId();
  let [text, setText] = useState('');
  let add = (typed: string) => {
    let next = [...value];
    for (let n of typed.split(',').map(t => t.trim()).filter(Boolean)) {
      if (!next.some(v => same(v, n))) {
        next.push(known.find(k => same(k, n)) || n);
      }
    }
    setText('');
    onChange(next);
  };
  return (
    <div className="fu-sendfield">
      <label htmlFor={id}>{label}</label>
      {value.length > 0 && (
        <ul className="fu-sendnames">
          {value.map(v => <li key={v}><span>{v}</span><button type="button" aria-label={`Take off ${v}`} onClick={() => onChange(value.filter(x => x !== v))}>×</button></li>)}
        </ul>
      )}
      <input id={id} list={`${id}-l`} value={text} placeholder={one} autoComplete="off"
        onChange={e => {
          let t = e.target.value;
          // (picked from the list: the whole name comes at once)
          let picked = !(e.nativeEvent as InputEvent).data && known.some(k => k === t);
          picked || t.includes(',') ? add(t) : setText(t);
        }}
        onKeyDown={e => {
          if (e.key === 'Enter' && text.trim()) {
            e.preventDefault();
            add(text);
          }
        }}
        onBlur={() => text.trim() && add(text)} />
      <datalist id={`${id}-l`}>{known.filter(k => !value.some(v => same(v, k))).slice(0, 300).map(k => <option key={k} value={k} />)}</datalist>
    </div>
  );
}

/** What goes with it, in the same order everywhere: a note, people, tags, a collection. None of it is needed. */
function Form({button, busy, onSend, other}: {button: string; busy: boolean; onSend: (w: With) => void; other?: React.ReactNode}) {
  let [w, setW] = useState<With>(EMPTY);
  let known = useApi<Choices>('/api/sent/choices').data;
  let id = useId();
  let send = (e: FormEvent) => {
    e.preventDefault();
    onSend(w);
  };
  return (
    <form className="fu-sendform" onSubmit={send}>
      <div className="fu-sendfield">
        <label htmlFor={`${id}n`}>Note</label>
        <textarea id={`${id}n`} rows={3} autoFocus value={w.note} onChange={e => setW({...w, note: e.target.value})}
          onKeyDown={e => {
            if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
              onSend(w);
            }
          }} />
      </div>
      <Names label="People" one="Who it’s about" value={w.people} onChange={people => setW({...w, people})} known={known?.people || []} />
      <Names label="Tags" one="Add a tag" value={w.tags} onChange={tags => setW({...w, tags})} known={known?.tags || []} />
      <div className="fu-sendfield">
        <label htmlFor={`${id}c`}>Collection</label>
        <input id={`${id}c`} list={`${id}cl`} value={w.collection} placeholder="Pick one, or type a new name" autoComplete="off" onChange={e => setW({...w, collection: e.target.value})} />
        <datalist id={`${id}cl`}>{(known?.collections || []).slice(0, 300).map(k => <option key={k} value={k} />)}</datalist>
      </div>
      <div className="fu-sendacts"><Btn primary type="submit" disabled={busy}>{button}</Btn>{other}</div>
    </form>
  );
}

const oops = (e: any) => ToastQueue.negative(e?.message || String(e));

/** Something from the bookmark or a browser's share: nothing is kept until Send is pressed. */
function New({url, title, text}: {url: string; title: string; text: string}) {
  let [busy, setBusy] = useState(false);
  let send = async (w: With) => {
    setBusy(true);
    try {
      let s = await post<Sent>('/api/sent', {url, title, text, ...w});
      navigate(`/send${qs({id: s.id})}`, {replace: true});
    } catch (e) {
      oops(e);
      setBusy(false);
    }
  };
  return (
    <PlacePage title="Send to Fusion">
      <div className="fu-sendone">
        <div className="fu-sendwhat"><b>{title || url || 'Text'}</b>{title && url && <span>{url}</span>}{text && <blockquote>{text.slice(0, 600)}</blockquote>}</div>
        <Form button="Send" busy={busy} onSend={w => void send(w)} />
      </div>
    </PlacePage>
  );
}

const tone = (s: Sent) => s.state === 'done' ? 'good' as const : s.state === 'failed' ? 'bad' as const : 'wait' as const;
const said = (s: Sent) => s.hold ? 'Not sent yet' : s.state === 'waiting' ? (s.error ? 'Trying again' : 'Waiting to be sent')
  : s.state === 'done' ? 'In your library' : s.state === 'failed' ? 'Not taken in' : s.ready >= s.total ? 'In your library' : 'Being read';

/** One sent thing: what goes with it, or where it is now. */
function One({id, fresh}: {id: string; fresh: boolean}) {
  let sent = useApi<Sent>(`/api/sent/${encodeURIComponent(id)}`);
  let [busy, setBusy] = useState(false);
  let [more, setMore] = useState(false);
  let s = sent.data;
  let going = !!s && !s.hold && (s.state === 'waiting' || s.state === 'reading');
  useEffect(() => {
    if (going) {
      let t = setInterval(sent.reload, 2000);
      return () => clearInterval(t);
    }
  }, [going, id]);
  if (sent.error) {
    return <PlacePage title="Sent to Fusion"><p className="fu-sendsay">This isn’t in the list any more. If it was sent, it’s in your library.</p><div className="fu-sendacts"><Act main href="/send">See what was sent</Act></div></PlacePage>;
  }
  if (!s) {
    return <Loading />;
  }
  let put_on = async (w: With) => {
    setBusy(true);
    try {
      await post(`/api/sent/${id}`, w);
      setMore(false);
      sent.reload();
      ToastQueue.positive(s!.hold ? 'Sent to Fusion' : 'Added to it', {timeout: 4000});
    } catch (e) {
      oops(e);
    }
    setBusy(false);
  };
  let drop = async () => {
    try {
      await del(`/api/sent/${id}`);
      navigate('/send', {replace: true});
      ToastQueue.info('It wasn’t sent. The original is where it was.', {timeout: 4000});
    } catch (e) {
      oops(e);
    }
  };
  let with_it = [...s.people, ...s.tags, s.collection].filter(Boolean);
  return (
    <PlacePage title={s.hold ? 'Send to Fusion' : 'Sent to Fusion'} lead={s.hold && fresh ? 'Fusion doesn’t have this yet.' : undefined}>
      <div className="fu-sendone">
        <div className="fu-sendwhat">
          <b>{s.name}</b>{s.url && s.url !== s.name && <span>{s.url}</span>}{s.files.length > 1 && <span>{s.files.map(f => f.name).join(', ')}</span>}
          {!s.hold && <State tone={tone(s)}>{said(s)}</State>}
          {s.error && <p role="status">{s.error}</p>}
          {!s.hold && (s.note || with_it.length > 0) && <p>{[s.note, with_it.join(', ')].filter(Boolean).join(' · ')}</p>}
        </div>
        {s.hold ? <Form button="Send" busy={busy} onSend={w => void put_on(w)} other={<Btn onPress={() => void drop()}>Don’t send</Btn>} /> : (
          <>
            {s.items.some(i => i.href) && (
              <List title={s.total > 1 ? `${s.ready} of ${s.total} in your library` : undefined}>
                {s.items.filter(i => i.href).map(i => <Row key={i.ref} icon="go" title={i.name || i.ref} href={i.href!} />)}
              </List>
            )}
            {more ? <Form button="Add" busy={busy} onSend={w => void put_on(w)} /> : <div className="fu-sendacts"><Btn onPress={() => setMore(true)}>Add a note, people or tags</Btn><Act href="/send">Everything sent</Act></div>}
          </>
        )}
      </div>
    </PlacePage>
  );
}

const BY: Record<string, string> = {menu: 'Right-click', finder: 'Finder', share: 'Share menu', service: 'Services menu', cli: 'Command line', web: 'Bookmark or share', browser: 'Browser'};

function when(at: number) {
  let d = new Date(at * 1000);
  let today = d.toDateString() === new Date().toDateString();
  return d.toLocaleString(undefined, today ? {hour: '2-digit', minute: '2-digit', hour12: false} : {day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit', hour12: false});
}

/** Where to send from, on this computer and any other. */
function Doors() {
  let menus = useApi<{on: boolean; system: string; places: string[]}>('/api/sent/menus');
  let m = menus.data;
  let turn = async (on: boolean) => {
    try {
      await put('/api/sent/menus', {on});
      menus.reload();
    } catch (e) {
      oops(e);
    }
  };
  let to = `${window.location.origin}/send`;
  let mark = `javascript:(()=>{let e=encodeURIComponent;window.open('${to}?url='+e(location.href)+'&title='+e(document.title)+'&text='+e((getSelection()+'').slice(0,4000)))})()`;
  return (
    <section className="fu-placelist">
      <div className="fu-placelisthead"><h2>Send from other apps</h2></div>
      <Fold id="menu" store="send.open" first={['menu']} title={m?.system === 'macos' ? 'Right-click and Share' : 'Right-click a file'} note={!m || m.system === 'macos' ? undefined : m.on ? 'On' : 'Off'}>
        {() => !m ? <Loading /> : m.system === 'macos' ? (
          <div className="fu-sendsay">
            <p>In Finder, right-click a file and choose Services › Send to Fusion. In other apps, select some text and do the same.</p>
            <p>For Fusion in the Share menu and Finder’s own marks, open System Settings, search for Extensions, and turn Fusion on.</p>
          </div>
        ) : (
          <div className="fu-sendsay">
            <p>{m.system === 'windows' ? 'Right-click a file or folder and choose Send to Fusion. On Windows 11 it’s under Show more options.'
              : m.places.length ? `Right-click a file or folder in ${m.places.join(' or ')} and choose Send to Fusion. In Files and Caja it’s under Scripts.` : 'No file manager Fusion knows was found here. Open with › Send to Fusion works in others.'}</p>
            <Btn onPress={() => void turn(!m.on)}>{m.on ? 'Turn off' : 'Turn on'}</Btn>
          </div>
        )}
      </Fold>
      <Fold id="browser" store="send.open" title="From a web page">
        {() => (
          <div className="fu-sendsay">
            <p>The extension for Chrome, Edge and Firefox saves a page as you see it, what you selected, or one part of it.</p>
            <p><Act href="/capture/browser">Add it to your browser</Act></p>
            <p>Without it, drag this to your bookmarks bar. Press it on any page to send the page, with what you’ve selected.</p>
            {/* (React won't write a javascript: address, so it's put on by hand) */}
            <p><a className="fu-btn fu-sm" ref={a => a?.setAttribute('href', mark)} onClick={e => e.preventDefault()}>Send to Fusion</a></p>
          </div>
        )}
      </Fold>
      <Fold id="cli" store="send.open" title="From the command line">
        {() => <div className="fu-sendsay"><pre>fusion send Lease.pdf --person "John" --tag house</pre><p>Files, folders and links. It works while Fusion is closed too.</p></div>}
      </Fold>
    </section>
  );
}

function All() {
  let all = useApi<{sent: Sent[]; waiting: number; hold: number}>('/api/sent');
  let going = !!all.data && (all.data.waiting > 0 || all.data.sent.some(s => s.state === 'reading'));
  useEffect(() => {
    let t = setInterval(all.reload, going ? 3000 : 15000);
    return () => clearInterval(t);
  }, [going]);
  return (
    <PlacePage title="Sent to Fusion" lead="What you sent from other apps. A copy comes in, and the original stays where it is.">
      {all.error && <ErrorNote error={all.error} onRetry={all.reload} />}
      {!all.data ? <Loading /> : (
        <List title="Lately" empty={all.data.sent.length ? undefined : 'Nothing yet. Right-click a file and choose Send to Fusion.'}>
          {all.data.sent.map(s => (
            <Row key={s.id} icon={s.url ? 'share' : s.files.some(f => f.folder) ? 'folder' : 'doc'} title={s.name} href={!s.hold && s.total === 1 && s.items[0]?.href || `/send${qs({id: s.id})}`}
              meta={[when(s.at), BY[s.by], s.error].filter(Boolean).join(' · ')} tags={[...s.people, ...s.tags]} end={<State tone={tone(s)}>{said(s)}</State>} />
          ))}
        </List>
      )}
      <Doors />
    </PlacePage>
  );
}

const LINK = /^https?:\/\/\S+$/i;

export default function SendPage() {
  let {params} = useLocation();
  let id = params.get('id');
  if (id) {
    return <One key={id} id={id} fresh={params.has('new')} />;
  }
  let text = (params.get('text') || '').trim();
  let url = (params.get('url') || '').trim();
  // (Android's share puts a page's address at the end of its text)
  if (!url) {
    let last = text.split(/\s+/).pop() || '';
    if (LINK.test(last)) {
      url = last;
      text = text.slice(0, text.length - last.length).trim();
    }
  }
  if (url && !LINK.test(url)) {
    text = [url, text].filter(Boolean).join('\n');
    url = '';
  }
  return url || text ? <New url={url} title={(params.get('title') || '').trim()} text={text} /> : <All />;
}
