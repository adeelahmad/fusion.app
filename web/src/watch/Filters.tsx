// What every watched folder leaves out (here and on remotes): the ready-made lists (system files, NAS folders, files
// still arriving, sync tools' folders), your own patterns, the folders never looked in, the file types and sizes
// taken; and "Try a path", which says whether a file would be taken, and if not, which rule leaves it out.
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post, useApi} from '../api';
import {Check, Chip} from '../ui/fusion';
import {Loading, Section} from '../components/Page';
import type {Folder} from './FolderDialog';

interface Preset {id: string; label: string; help: string; patterns: string[]}
interface FiltersData {presets: Preset[]; settings: Record<string, any>; defaults: Record<string, any>}
interface Verdict {taken: boolean; reason: string; why: string; pattern: string | null; folder: string | null; relative: string}

const toLines = (v: any) => (Array.isArray(v) ? v : String(v || '').split(',')).join('\n');
const fromLines = (s: string) => s.split('\n').map(x => x.trim()).filter(Boolean);
const shown = (p: string) => p.replace(/^\\([#!])/, '$1').replace('\r', '');

export function WatchFilters({folders, onSaved}: {folders: Folder[]; onSaved?: () => void}) {
  let f = useApi<FiltersData>('/api/watch/filters');
  let [presets, setPresets] = useState<string[]>([]);
  let [ignore, setIgnore] = useState('');
  let [skip, setSkip] = useState('');
  let [exts, setExts] = useState('');
  let [minSize, setMinSize] = useState('');
  let [maxSize, setMaxSize] = useState('');
  let [hidden, setHidden] = useState(false);
  let [poll, setPoll] = useState(5);
  let [busy, setBusy] = useState(false);
  let [open, setOpen] = useState<string | null>(null);
  let load = (d: FiltersData) => {
    let s = d.settings;
    setPresets(s.watch_ignore_presets || []);
    setIgnore(toLines(s.ignore));
    setSkip(toLines(s.watch_skip));
    setExts((s.extensions || []).join(', '));
    setMinSize(s.min_size || '');
    setMaxSize(s.max_size || '');
    setHidden(!!s.include_hidden);
    setPoll(Number(s.remote_poll_minutes || 5));
  };
  useEffect(() => {
    if (f.data) {
      load(f.data);
    }
  }, [f.data]);
  if (!f.data) {
    return <Section title="What every folder leaves out">{f.error ? <span className={style({color: 'negative'})}>{f.error.message}</span> : <Loading />}</Section>;
  }
  let s = f.data.settings;
  let values: Record<string, any> = {
    watch_ignore_presets: presets, ignore: fromLines(ignore), watch_skip: fromLines(skip),
    extensions: exts.split(',').map(x => x.trim().replace(/^\./, '')).filter(Boolean), min_size: minSize.trim(), max_size: maxSize.trim(),
    include_hidden: hidden, remote_poll_minutes: poll
  };
  let changed = Object.fromEntries(Object.entries(values).filter(([k, v]) => JSON.stringify(v) !== JSON.stringify(s[k] ?? (Array.isArray(v) ? [] : ''))));
  let save = async () => {
    setBusy(true);
    try {
      await post('/api/settings', changed);
      ToastQueue.positive('Saved: the next look goes by these', {timeout: 3000});
      f.reload();
      onSaved?.();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <Section title="What every folder leaves out" description="The rules every watched folder goes by, here and on remotes (a folder can add its own, or go by its own alone). On a remote, folders these leave out aren't even listed.">
      <div className="fu-presets">
        {f.data.presets.map(p => (
          <div key={p.id} className="fu-preset">
            <Check checked={presets.includes(p.id)} onChange={on => setPresets(on ? [...presets, p.id] : presets.filter(x => x !== p.id))}>
              <b>{p.label}</b>
            </Check>
            <span className="fu-muted" style={{fontSize: 14}}>{p.help}</span>
            {open === p.id ? (
              <div className="fu-patterns">{p.patterns.map(x => <code key={x}>{shown(x)}</code>)}</div>
            ) : (
              <button type="button" className="fu-link" style={{fontSize: 14, alignSelf: 'flex-start'}} onClick={() => setOpen(p.id)}>
                {`Show its ${p.patterns.length} patterns`}
              </button>
            )}
          </div>
        ))}
      </div>
      <div className={style({display: 'grid', gridTemplateColumns: {default: ['1fr'], lg: ['1fr', '1fr']}, gap: 16})}>
        <TextArea label="Your own patterns" value={ignore} onChange={setIgnore} placeholder={'*.tmp\nBackups.backupdb\n2019/**'}
          description="One a line, as in a .fusionignore (or .pyttsignore) file (runs leave these out too)." />
        <TextArea label="Never look in" value={skip} onChange={setSkip} placeholder={'~/Library\nnode_modules/'}
          description="Folders (paths or patterns) no look goes into: Fusion's own folders never are either." />
      </div>
      <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'})}>
        <TextField label="File types" value={exts} onChange={setExts} description="Without the dot, comma separated" styles={style({width: 420})} />
        <TextField label="Smallest" value={minSize} onChange={setMinSize} placeholder="100k" styles={style({width: 140})} />
        <TextField label="Largest" value={maxSize} onChange={setMaxSize} placeholder="2G" styles={style({width: 140})} />
        <NumberField label="List remote folders every (minutes)" value={poll} onChange={setPoll} minValue={1} maxValue={1440} styles={style({width: 240})} />
        <Switch isSelected={hidden} onChange={setHidden}>Hidden files too</Switch>
      </div>
      <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
        <Button variant="accent" isPending={busy} isDisabled={!Object.keys(changed).length} onPress={save}>Save</Button>
        {!!Object.keys(changed).length && <Button variant="secondary" onPress={() => load(f.data!)}>Undo changes</Button>}
        <Button variant="secondary" isDisabled={JSON.stringify(presets) === JSON.stringify(f.data.defaults.watch_ignore_presets)}
          onPress={() => setPresets([...f.data!.defaults.watch_ignore_presets])}>All the ready-made lists</Button>
      </div>
      <PathTester folders={folders} />
    </Section>
  );
}

function PathTester({folders}: {folders: Folder[]}) {
  let [path, setPath] = useState('');
  let [fileSize, setFileSize] = useState('');
  let [folder, setFolder] = useState('auto');
  let [v, setV] = useState<Verdict | null>(null);
  let [err, setErr] = useState('');
  let run = async () => {
    setErr('');
    try {
      setV(await post<Verdict>('/api/watch/filters/test', {path: path.trim(), size: fileSize.trim() || undefined,
        folder: folder === 'auto' ? undefined : Number(folder)}));
    } catch (e: any) {
      setV(null);
      setErr(e.message);
    }
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8, paddingTop: 8})}>
      <span className={style({font: 'heading-xs'})}>Try a path</span>
      <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'})}>
        <TextField label="A file's path" value={path} onChange={v2 => {
          setPath(v2);
          setV(null);
        }} placeholder="/Volumes/NAS/Calls/@eaDir/a.m4a or gdrive:Recordings/2024/a.m4a" styles={style({flexGrow: 1, minWidth: 320})} />
        <TextField label="Its size" value={fileSize} onChange={setFileSize} placeholder="25MB" styles={style({width: 120})} />
        <Picker label="By the rules of" value={folder} onChange={k => setFolder(String(k))} styles={style({width: 260})}>
          {[<PickerItem key="auto" id="auto">The folder it's in</PickerItem>,
            ...folders.map(x => <PickerItem key={x.id} id={String(x.id)}>{x.path}</PickerItem>)]}
        </Picker>
        <Button variant="secondary" isDisabled={!path.trim()} onPress={run}>Try it</Button>
      </div>
      {v && (
        <div className="fu-verdict">
          <Chip tone={v.taken ? 'positive' : 'notice'}>{v.taken ? 'Taken' : 'Left out'}</Chip>
          <span>{v.taken ? `It would be taken${v.folder ? ` from ${v.folder}` : ''}.` : `Because ${v.why}.`}</span>
          {!v.folder && <span className="fu-muted">(not in a watched folder: checked by the rules for every folder)</span>}
        </div>
      )}
      {err && <span className={style({font: 'body-sm', color: 'negative'})}>{err}</span>}
    </div>
  );
}
