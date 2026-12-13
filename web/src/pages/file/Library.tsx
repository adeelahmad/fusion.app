// What a recording is and how it's labelled, on its page: its class (conversation, mixed, music: what the
// music check found, and yours), its cover (uploaded, in the file, beside it) and your changes to its tags
// (kept in Fusion: the file itself is never changed).

import {useEffect, useMemo, useRef, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {MenuTrigger, Menu, MenuItem, MenuSection, Header, Heading as MenuHeading} from '@react-spectrum/s2/Menu';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ComboBox, ComboBoxItem} from '@react-spectrum/s2/ComboBox';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import ChevronDown from '@react-spectrum/s2/icons/ChevronDown';
import Image from '@react-spectrum/s2/icons/Image';
import {del, patch, put, useApi} from '../../api';
import {ago} from '../../format';
import {CLASS_HELP, CLASS_LABEL, ClassBadge, RecordingClass, classOf} from '../../components/ClassBadge';

export interface ClassInfo {
  id: number;
  class: RecordingClass;
  auto: RecordingClass | null;
  chosen: RecordingClass | null;
  chosen_at: number | null;
  category: string | null;
  speech_s: number | null;
  kind: string | null;
  status: string | null;
  skipped_as_music: boolean;
  transcribe?: boolean;
  job?: string;
}

const FOUND: Record<string, string> = {music_likely: 'music', mixed: 'speech and music', speech_likely: 'speech',
  uncertain: 'couldn’t tell'};

/** What the music check found, in words. */
export function foundText(c: ClassInfo | null): string {
  if (!c) {
    return '';
  }
  if (!c.category) {
    return 'The music check hasn’t heard it';
  }
  let secs = c.speech_s != null && c.category !== 'music_likely' ? ` (${Math.round(c.speech_s)} s of speech)` : '';
  return `The music check heard ${FOUND[c.category] || c.category}${secs}`;
}

/** The class badge and the menu that changes it. A recording skipped as music that isn't music any more is
 * transcribed: onJob gets the job. */
export function ClassControl({fileId, tick, onChanged, onJob}: {fileId: number; tick: number; onChanged: () => void; onJob: (job: string) => void}) {
  let res = useApi<ClassInfo>(`/api/files/${fileId}/class?v=${tick}`);
  let c = res.data;
  let choose = async (k: string) => {
    try {
      let r = await put<ClassInfo>(`/api/files/${fileId}/class`, {class: k});
      res.setData(r);
      if (r.job) {
        onJob(r.job);
        ToastQueue.info('Not music after all: transcribing it now.', {timeout: 5000});
      } else if (r.class === 'music') {
        ToastQueue.positive('Moved to Music: it’s left out of the library, people and the graph. Settings > Music lists it.',
          {timeout: 6000});
      } else {
        ToastQueue.positive(`Marked ${CLASS_LABEL[r.class].toLowerCase()}`, {timeout: 3000});
      }
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  if (!c) {
    return null;
  }
  return (
    <span className={style({display: 'inline-flex', alignItems: 'center', gap: 4, flexWrap: 'wrap', minWidth: 0})}>
      <ClassBadge value={c.class} title={c.class === 'duplicate' ? CLASS_HELP.duplicate : `${CLASS_HELP[classOf(c.class)]} ${foundText(c)}.${c.chosen ? ' Set by you.' : ''}`} />
      {c.class === 'duplicate' ? null : <MenuTrigger>
        <ActionButton size="XS" isQuiet aria-label="Change what it is"><ChevronDown /></ActionButton>
        <Menu onAction={k => choose(String(k))} selectionMode="single" selectedKeys={[c.chosen || 'auto']}>
          <MenuSection>
            <Header><MenuHeading>It is</MenuHeading></Header>
            {(['conversation', 'mixed', 'music'] as RecordingClass[]).map(k => (
              <MenuItem key={k} id={k} textValue={CLASS_LABEL[k]}>
                <Text slot="label">{CLASS_LABEL[k]}</Text>
                <Text slot="description">{CLASS_HELP[k]}</Text>
              </MenuItem>
            ))}
          </MenuSection>
          <MenuSection>
            <MenuItem id="auto" textValue="As the music check found it">
              <Text slot="label">As the music check found it</Text>
              <Text slot="description">{`${foundText(c)}: ${CLASS_LABEL[classOf(c.auto)].toLowerCase()}`}</Text>
            </MenuItem>
          </MenuSection>
        </Menu>
      </MenuTrigger>}
      <span className={style({font: 'ui-xs', color: 'neutral-subdued'})}>
        {c.class === 'duplicate' ? 'hidden: see below'
          : c.chosen ? `set by you · the music check heard ${c.category ? FOUND[c.category] || c.category : 'nothing yet'}`
          : c.category ? `as the music check heard it${c.speech_s != null && c.category !== 'music_likely' ? ` (${Math.round(c.speech_s)} s of speech)` : ''}`
          : 'not checked for music'}
      </span>
    </span>
  );
}

interface CoverInfo {
  id: number;
  source: 'uploaded' | 'embedded' | 'folder' | null;
  sources: string[];
  uploaded: {type: string; size: number; at: number} | null;
  embedded_stream: number | null;
  folder_file: string | null;
}

const MAX_COVER = 10 * 1024 * 1024;

/** The recording's cover, with Upload and Remove (an uploaded one is kept in Fusion, not written into the file). */
export function CoverArt({fileId, tick}: {fileId: number; tick: number}) {
  let [n, setN] = useState(0);
  let res = useApi<CoverInfo>(`/api/files/${fileId}/cover/info?v=${tick}-${n}`);
  let [broken, setBroken] = useState(false);
  let input = useRef<HTMLInputElement>(null);
  let info = res.data;
  useEffect(() => setBroken(false), [info?.source, n, tick]);
  let upload = (file: File) => {
    if (file.size > MAX_COVER) {
      ToastQueue.negative('That picture is over 10 MB: pick a smaller one.');
      return;
    }
    let reader = new FileReader();
    reader.onload = async () => {
      try {
        await put(`/api/files/${fileId}/cover`, {data: String(reader.result)});
        setN(x => x + 1);
        ToastQueue.positive('Cover saved in Fusion (the file itself is unchanged)', {timeout: 3000});
      } catch (e: any) {
        ToastQueue.negative(e.message);
      }
    };
    reader.readAsDataURL(file);
  };
  let remove = async () => {
    try {
      await del(`/api/files/${fileId}/cover`);
      setN(x => x + 1);
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let where = info?.source === 'uploaded' ? 'Uploaded to Fusion'
    : info?.source === 'embedded' ? 'From the file’s own tags'
    : info?.source === 'folder' ? `From ${info.folder_file} beside it` : 'No cover yet';
  let shown = !!info?.source && !broken;
  return (
    <div className="fu-cover" title={where}>
      {shown ? (
        <img src={`/api/files/${fileId}/cover?v=${tick}-${n}`} alt={`Cover (${where.toLowerCase()})`} onError={() => setBroken(true)} />
      ) : (
        <Image aria-hidden />
      )}
      <div className="fu-coveracts">
        <button type="button" onClick={() => input.current?.click()}>{shown ? 'Change' : 'Add cover'}</button>
        {info?.source === 'uploaded' && <button type="button" onClick={remove} aria-label="Remove the uploaded cover">Remove</button>}
      </div>
      <input ref={input} type="file" accept="image/jpeg,image/png,image/webp,image/gif" hidden onChange={e => {
        let f = e.target.files?.[0];
        if (f) {
          upload(f);
        }
        e.target.value = '';
      }} />
    </div>
  );
}

interface TagsDoc {
  id: number;
  original: Record<string, string>;
  edited: Record<string, string | null>;
  tags: Record<string, string>;
  changed_at: number | null;
  common: string[];
}

/** The file's tags with your changes: edit, take away, add, undo. Kept in Fusion; the file is never written. */
export function TagsPanel({fileId, onChanged}: {fileId: number; onChanged?: () => void}) {
  let [n, setN] = useState(0);
  let res = useApi<TagsDoc>(`/api/files/${fileId}/tags?v=${n}`);
  let [draft, setDraft] = useState<Record<string, string>>({});
  let [newKey, setNewKey] = useState('');
  let [newValue, setNewValue] = useState('');
  let [busy, setBusy] = useState(false);
  let doc = res.data;
  useEffect(() => setDraft({}), [doc]);
  let keys = useMemo(() => {
    if (!doc) {
      return [];
    }
    let all = [...Object.keys(doc.original), ...Object.keys(doc.edited).filter(k => !(k in doc!.original))];
    let first = ['title', 'artist', 'album', 'album_artist', 'date', 'genre', 'track'];
    return all.sort((a, b) => {
      let ia = first.indexOf(a.toLowerCase()), ib = first.indexOf(b.toLowerCase());
      return (ia < 0 ? 99 : ia) - (ib < 0 ? 99 : ib) || a.localeCompare(b);
    });
  }, [doc]);
  let send = async (body: Record<string, unknown>, done?: string) => {
    setBusy(true);
    try {
      await patch(`/api/files/${fileId}/tags`, body);
      setN(x => x + 1);
      onChanged?.();
      if (done) {
        ToastQueue.positive(done, {timeout: 3000});
      }
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  if (!doc) {
    return null;
  }
  let dirty = Object.keys(draft).filter(k => draft[k] !== (doc!.tags[k] ?? ''));
  let suggestions = doc.common.filter(k => !(k in doc!.tags));
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>
        Kept in Fusion: the recording’s file is never changed.{doc.changed_at ? ` Last changed ${ago(doc.changed_at)}.` : ''}
      </span>
      {!keys.length && <span className={style({font: 'body', color: 'neutral-subdued'})}>The file has no tags. Add one below.</span>}
      {keys.map(k => {
        let removed = k in doc!.edited && doc!.edited[k] === null;
        let added = !(k in doc!.original);
        let changed = k in doc!.edited && !removed && !added;
        return (
          <div key={k} className={style({display: 'flex', alignItems: 'end', gap: 8})}>
            <TextField label={k} value={draft[k] ?? (removed ? '' : doc!.tags[k] ?? '')} isDisabled={removed || busy}
              onChange={v => setDraft(d => ({...d, [k]: v}))} styles={style({flexGrow: 1, minWidth: 0})}
              description={removed ? `Taken away (the file has “${doc!.original[k]}”)` : changed ? `The file has “${doc!.original[k]}”` : added ? 'Added in Fusion' : undefined} />
            {k in doc!.edited ? (
              <ActionButton size="S" isDisabled={busy} onPress={() => send({reset: [k]})}>
                <Text>{added ? 'Remove' : 'Undo'}</Text>
              </ActionButton>
            ) : (
              <ActionButton size="S" isQuiet isDisabled={busy} aria-label={`Take away ${k}`} onPress={() => send({remove: [k]})}>
                <Text>Take away</Text>
              </ActionButton>
            )}
          </div>
        );
      })}
      <div className={style({display: 'flex', alignItems: 'end', gap: 8, flexWrap: 'wrap'})}>
        <ComboBox label="Add a tag" allowsCustomValue inputValue={newKey} onInputChange={setNewKey} placeholder="title, artist, album…"
          styles={style({width: 180})} defaultItems={suggestions.map(k => ({id: k, name: k}))}>
          {item => <ComboBoxItem id={item.id} textValue={item.name}>{item.name}</ComboBoxItem>}
        </ComboBox>
        <TextField label="Value" value={newValue} onChange={setNewValue} styles={style({flexGrow: 1, minWidth: 140})} />
        <Button variant="secondary" isDisabled={!newKey.trim() || busy} onPress={async () => {
          await send({set: {[newKey.trim()]: newValue}}, `Tag ${newKey.trim()} added`);
          setNewKey('');
          setNewValue('');
        }}>Add</Button>
      </div>
      <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
        <Button variant="accent" isDisabled={!dirty.length || busy} isPending={busy}
          onPress={() => send({set: Object.fromEntries(dirty.map(k => [k, draft[k]]))}, 'Tags saved in Fusion')}>
          Save
        </Button>
        {!!Object.keys(doc.edited).length && (
          <Button variant="secondary" isDisabled={busy} onPress={() => send({reset: true}, 'Back to the file’s own tags')}>
            Undo every change
          </Button>
        )}
      </div>
    </div>
  );
}
