// The clipboard history (ADR-138): what you copied on this computer, kept only once you turn it on. Searched here,
// in Quick Search and by Fusion's keyboard. Forbidden apps, a limit or none, and Clear are all here.
import {useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {Button} from '@react-spectrum/s2/Button';
import {DialogTrigger} from '@react-spectrum/s2/Dialog';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {api, del, get, post, put, qs, useApi} from '../api';
import {pausedUntil, pauseClips, resumeClips} from '../capture/clips';
import {ago, dateTime, plural, size} from '../format';
import {Empty, ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';

interface App {id: string; name: string}
interface Settings {on: boolean; days: number; gb: number; pictures: boolean; skip_secrets: boolean; forbidden: App[]; closed: boolean; until: number}
interface View {settings: Settings; paused: boolean; size: {clips: number; bytes: number}; apps: App[]; captures: boolean; helper: boolean}
interface Clip {
  id: string; kind: 'text' | 'link' | 'picture' | 'files'; text: string; cut?: boolean; app: string; app_name: string;
  last: number; uses: number; bytes: number; mime: string;
}
interface Clips {items: Clip[]; next: number | null}

const row = style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'});
const column = style({display: 'flex', flexDirection: 'column', gap: 16});
const muted = style({font: 'body-sm', color: 'neutral-subdued'});
const plain = style({listStyleType: 'none', padding: 0, margin: 0});
const item = style({
  display: 'flex', gap: 12, alignItems: 'center', justifyContent: 'space-between', paddingY: 8,
  borderWidth: 0, borderBottomWidth: 1, borderStyle: 'solid', borderColor: 'gray-200'
});
const what = style({display: 'flex', flexDirection: 'column', gap: 2, minWidth: 0});
const words = style({font: 'body', whiteSpace: 'pre-wrap', overflowWrap: 'anywhere', lineClamp: 4});
const picture = {maxWidth: 240, maxHeight: 140, objectFit: 'contain' as const, borderRadius: 6};

function oops(e: unknown) {
  ToastQueue.negative(e instanceof Error ? e.message : String(e), {timeout: 6000});
}

const NAMES = {text: 'Text', link: 'Link', picture: 'Picture', files: 'Files'};

async function copy(c: Clip) {
  try {
    if (c.kind === 'picture') {
      let r = await fetch(`/api/clips/${c.id}/content`, {credentials: 'same-origin'});
      let b = await r.blob();
      await navigator.clipboard.write([new ClipboardItem({[b.type]: b})]);
    } else {
      await navigator.clipboard.writeText(c.cut ? await api<string>(`/api/clips/${c.id}/content`) : c.text);
    }
    await post(`/api/clips/${c.id}/used`);
    ToastQueue.positive('Copied.', {timeout: 3000});
  } catch (e) {
    oops(e);
  }
}

async function keep(c: Clip) {
  try {
    let text = c.cut ? await api<string>(`/api/clips/${c.id}/content`) : c.text;
    let out = await post<{new: boolean}>('/api/dictionary', {kind: 'snippet', text});
    ToastQueue.positive(out.new ? 'Added to your dictionary as a snippet.' : 'That was in your dictionary already.', {timeout: 5000});
  } catch (e) {
    oops(e);
  }
}

function History({view, onChanged}: {view: View; onChanged: () => void}) {
  let [q, setQ] = useState('');
  let [kind, setKind] = useState('all');
  let [app, setApp] = useState('all');
  let path = `/api/clips${qs({q, kind: kind === 'all' ? null : kind, app: app === 'all' ? null : app})}`;
  let res = useApi<Clips>(path);
  // older pages, for the search they were asked for
  let [more, setMore] = useState<{path: string; items: Clip[]; next: number | null} | null>(null);
  let [gone, setGone] = useState<Set<string>>(new Set());
  let older = more?.path === path ? more : null;
  let items = [...(res.data?.items || []), ...(older?.items || [])].filter(c => !gone.has(c.id));
  let next = older ? older.next : res.data?.next ?? null;
  let load = async () => {
    try {
      let p = await get<Clips>(`${path}${path.includes('?') ? '&' : '?'}before=${next}`);
      setMore({path, items: [...(older?.items || []), ...p.items], next: p.next});
    } catch (e) {
      oops(e);
    }
  };
  let remove = async (c: Clip) => {
    try {
      await del(`/api/clips/${c.id}`);
      setGone(g => new Set(g).add(c.id));
      onChanged();
    } catch (e) {
      oops(e);
    }
  };
  let looking = Boolean(q) || kind !== 'all' || app !== 'all';
  return (
    <Section title="History" description={`${plural(view.size.clips, 'clip')}, ${size(view.size.bytes)}`} attn="low">
      <div className={column}>
        <div className={row}>
          <SearchField aria-label="Search what you copied" placeholder="Search" value={q} onChange={setQ} styles={style({width: 280})} />
          <Picker aria-label="Kind" value={kind} onChange={k => setKind(String(k))} styles={style({width: 140})}>
            <PickerItem id="all">Everything</PickerItem>
            <PickerItem id="text">Text</PickerItem>
            <PickerItem id="link">Links</PickerItem>
            <PickerItem id="picture">Pictures</PickerItem>
            <PickerItem id="files">Files</PickerItem>
          </Picker>
          {view.apps.length > 0 && (
            <Picker aria-label="App" value={app} onChange={k => setApp(String(k))} styles={style({width: 180})}>
              {[<PickerItem key="all" id="all">Every app</PickerItem>, ...view.apps.map(a => <PickerItem key={a.id} id={a.id}>{a.name || a.id}</PickerItem>)]}
            </Picker>
          )}
        </div>
        <ErrorNote error={res.error} onRetry={res.reload} />
        {!res.data && !res.error && <Loading />}
        {res.data && items.length === 0 && (looking
          ? <Empty title="Nothing found">Try fewer letters, or another kind or app.</Empty>
          : <Empty title="Nothing copied yet">{view.settings.on ? 'What you copy shows up here.' : 'Turn on the clipboard history above, then copy something.'}</Empty>)}
        <ul className={plain} aria-label="Clips">
          {items.map(c => (
            <li key={c.id} className={item}>
              <div className={what}>
                {c.kind === 'picture'
                  ? <img src={`/api/clips/${c.id}/content`} alt={c.text ? `Copied picture: ${c.text.slice(0, 100)}` : 'Copied picture'} loading="lazy" style={picture} />
                  : <span className={words} dir="auto">{c.text}{c.cut ? '…' : ''}</span>}
                <span className={muted} title={dateTime(c.last / 1000)}>{[NAMES[c.kind], c.app_name || c.app, ago(c.last / 1000), size(c.bytes)].filter(Boolean).join(' · ')}</span>
              </div>
              <div className={style({display: 'flex', gap: 4, flexShrink: 0, flexWrap: 'wrap', justifyContent: 'end'})}>
                <ActionButton size="S" onPress={() => copy(c)}>Copy</ActionButton>
                {c.kind !== 'picture' && <ActionButton size="S" onPress={() => keep(c)}>Save as snippet</ActionButton>}
                <ActionButton size="S" onPress={() => remove(c)}>Delete</ActionButton>
              </div>
            </li>
          ))}
        </ul>
        {next != null && <div><Button variant="secondary" onPress={load}>Show older</Button></div>}
      </div>
    </Section>
  );
}

/** Pause and Resume, above everything while the history is on; how it stands is always said. */
function Pausing({view, reload}: {view: View; reload: () => void}) {
  let act = (p: Promise<unknown>) => p.then(reload, oops);
  return (
    <Section title={view.paused ? pausedUntil(view.settings.until) : 'Keeping what you copy'} attn="low"
      description={view.paused ? 'What you copy now is never kept, not even after you resume.' : 'Pause before you copy something private.'}>
      {view.paused
        ? <div className={row}><Button variant="accent" onPress={() => act(resumeClips())}>Resume</Button></div>
        : (
          <div className={row} role="group" aria-label="Pause the clipboard history">
            <span>Pause</span>
            <ActionButton onPress={() => act(pauseClips(15))}>15 minutes</ActionButton>
            <ActionButton onPress={() => act(pauseClips(60))}>1 hour</ActionButton>
            <ActionButton onPress={() => act(pauseClips())}>Until I resume</ActionButton>
          </div>
        )}
    </Section>
  );
}

function Kept({view, onChange}: {view: View; onChange: (c: Partial<Settings>) => void}) {
  let s = view.settings;
  let [name, setName] = useState('');
  let others = view.apps.filter(a => a.id && !s.forbidden.some(f => f.id.toLowerCase() === a.id.toLowerCase()));
  let forbid = (a: App) => onChange({forbidden: [...s.forbidden, a]});
  return (
    <Section title="What’s kept">
      <div className={column} style={{maxWidth: 640}}>
        <Switch isSelected={s.on} onChange={on => onChange({on})}>Keep a history of what you copy</Switch>
        {view.captures && (
          <>
            <Switch isSelected={s.closed} isDisabled={!s.on} onChange={closed => onChange({closed})}>Keep going while Fusion is closed</Switch>
            {s.on && s.closed && (
              <span className={muted}>
                {view.helper
                  ? 'After you quit Fusion, a small part of it goes on in the background and starts when you log in. Turn this off to stop it.'
                  : 'The background part isn’t running. Open Fusion.app once. If this stays, allow Fusion in System Settings › General › Login Items.'}
              </span>
            )}
          </>
        )}
        <span className={muted}>
          {view.captures
            ? 'macOS may ask once whether Fusion may read what other apps copy: choose Allow. It’s kept on this computer unless you turn on sync, no AI can read it, and it isn’t in your backups.'
            : 'Copying is only watched by Fusion.app on a Mac. The history is kept on this computer unless you turn on sync.'}
        </span>
        <span><a href="/settings/sync">Sync with your other devices</a></span>
        <Switch isSelected={s.pictures} onChange={pictures => onChange({pictures})}>Keep pictures too</Switch>
        <Switch isSelected={s.skip_secrets} onChange={skip_secrets => onChange({skip_secrets})}>Leave out what looks like a password or a key</Switch>
        <div className={row} style={{alignItems: 'flex-start', gap: 16}}>
          <NumberField label="Keep for (days)" minValue={0} maxValue={36500} value={s.days} onChange={days => Number.isFinite(days) && days !== s.days && onChange({days})}
            description={s.days ? 'Older clips are deleted.' : '0: for good.'} styles={style({width: 180})} />
          <NumberField label="Up to (GB)" minValue={0} step={0.5} value={s.gb} onChange={gb => Number.isFinite(gb) && gb !== s.gb && onChange({gb})}
            description={s.gb ? 'Past this, the oldest are deleted.' : '0: no limit.'} styles={style({width: 180})} />
        </div>
        <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
          <h3 className={style({font: 'title', margin: 0})}>Forbidden apps</h3>
          <span className={muted}>Nothing is kept from these. What an app marks as secret or passing is never kept, whichever app it is.</span>
          <ul className={plain} aria-label="Forbidden apps">
            {s.forbidden.map(a => (
              <li key={a.id} className={item}>
                <span>{a.name || a.id}{a.name && <span className={muted}>{` ${a.id}`}</span>}</span>
                <ActionButton size="S" isQuiet aria-label={`Remove ${a.name || a.id}`} onPress={() => onChange({forbidden: s.forbidden.filter(f => f.id !== a.id)})}>Remove</ActionButton>
              </li>
            ))}
          </ul>
          <form className={row} style={{alignItems: 'flex-end'}} onSubmit={e => { e.preventDefault(); if (name.trim()) { forbid({id: name.trim(), name: ''}); setName(''); } }}>
            {others.length > 0 && (
              <Picker label="An app you copied from" placeholder="Choose" value={null} onChange={k => { let a = others.find(x => x.id === k); if (a) forbid(a); }} styles={style({width: 220})}>
                {others.map(a => <PickerItem key={a.id} id={a.id}>{a.name || a.id}</PickerItem>)}
              </Picker>
            )}
            <TextField label="Or its bundle id" placeholder="com.example.app" value={name} onChange={setName} styles={style({width: 240})} />
            <Button type="submit" variant="secondary" isDisabled={!name.trim()}>Add</Button>
          </form>
        </div>
      </div>
    </Section>
  );
}

export default function ClipboardPage() {
  let res = useApi<View>('/api/clips/settings');
  let [cleared, setCleared] = useState(0);
  let change = async (c: Partial<Settings>) => {
    try {
      await put('/api/clips/settings', c);
      res.reload();
    } catch (e) {
      oops(e);
    }
  };
  // a pause that runs out shows by itself
  let until = res.data?.paused ? res.data.settings.until : 0;
  let {reload} = res;
  useEffect(() => {
    if (until > 0) {
      let t = setTimeout(reload, Math.min(Math.max(until - Date.now(), 0) + 500, 2 ** 31 - 1));
      return () => clearTimeout(t);
    }
  }, [until, reload]);
  return (
    <Page>
      <PageHeader title="Clipboard" description="What you copied, kept once you turn it on. Find it again here, in Quick Search or with Fusion’s keyboard."
        actions={res.data && res.data.size.clips > 0 && (
          <DialogTrigger>
            <Button variant="secondary">Clear the history</Button>
            <AlertDialog variant="destructive" title="Clear the clipboard history?" primaryActionLabel="Clear" cancelLabel="Cancel"
              onPrimaryAction={() => del('/api/clips').then(() => { setCleared(n => n + 1); res.reload(); }, oops)}>
              {`${plural(res.data.size.clips, 'clip')} will be deleted from this computer. This can’t be undone. Your snippets stay, and so does what your other devices keep.`}
            </AlertDialog>
          </DialogTrigger>
        )} />
      <ErrorNote error={res.error} onRetry={res.reload} />
      {!res.data && !res.error && <Loading />}
      {res.data?.settings.on && <Pausing view={res.data} reload={res.reload} />}
      {/* what you copied comes first once there's any; until then, turning it on */}
      {res.data && res.data.size.clips === 0 && <Kept view={res.data} onChange={change} />}
      {res.data && <History key={`history-${cleared}`} view={res.data} onChanged={res.reload} />}
      {res.data && res.data.size.clips > 0 && <Kept view={res.data} onChange={change} />}
    </Page>
  );
}
