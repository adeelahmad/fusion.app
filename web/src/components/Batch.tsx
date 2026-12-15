// Batch actions on recordings - export, add to a collection, re-process, forget - for any grid. A target is
// some ids, a whole search (every match, not just this page) or a collection.
import {ReactNode, useState} from 'react';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Content} from '@react-spectrum/s2/Content';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Button} from '@react-spectrum/s2/Button';
import {download} from '../download';
import {CheckboxGroup, Checkbox} from '@react-spectrum/s2/CheckboxGroup';
import {RadioGroup, Radio} from '@react-spectrum/s2/RadioGroup';
import {TextField} from '@react-spectrum/s2/TextField';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Switch} from '@react-spectrum/s2/Switch';
import {Slider} from '@react-spectrum/s2/Slider';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {Form} from '@react-spectrum/s2/Form';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post, useApi, Collection} from '../api';
import {runInBackground} from '../jobs';
import {plural} from '../format';
import {navigate} from '../router';
import {collectionsChanged} from '../App';
import {Prep, PrepOptions} from './PrepOptions';
import {ErrorNote} from './Page';
import {FieldInput} from '../pages/file/Details';
import {NeedsAI} from './SetUpAI';

/** Recordings to act on: some ids, a whole search (every match, not just a page) or a collection - those two
 * less any `except` (picked all, then a few left out). */
export type Target = {ids: number[]} | {query: Record<string, string[]>; except?: number[]} | {collection: number | string; except?: number[]};
type Kind = 'export' | 'collection' | 'reprocess' | 'rest' | 'forget' | 'edit' | 'graph';

interface Open {
  kind: Kind;
  target: Target;
  count: number;
}

/** State for the batch dialogs: open(kind, target, count) and the dialogs element to render once. */
export function useBatch(onChanged?: () => void) {
  let [open, setOpen] = useState<Open | null>(null);
  let close = () => setOpen(null);
  let dialogs: ReactNode = (
    <DialogContainer onDismiss={close}>
      {open?.kind === 'export' && <ExportDialog target={open.target} count={open.count} />}
      {open?.kind === 'collection' && <AddToCollectionDialog target={open.target} count={open.count} onDone={onChanged} />}
      {open?.kind === 'reprocess' && <ReprocessDialog target={open.target} count={open.count} onDone={onChanged} />}
      {open?.kind === 'edit' && <EditDialog target={open.target} count={open.count} onDone={onChanged} />}
      {open?.kind === 'graph' && <GraphDialog target={open.target} count={open.count} onDone={onChanged} />}
      {open?.kind === 'rest' && (
        <AlertDialog
          title={`Transcribe the rest of ${plural(open.count, 'recording')}?`}
          primaryActionLabel="Transcribe the rest"
          cancelLabel="Cancel"
          onPrimaryAction={() => runInBackground({
            title: `Transcribing the rest of ${plural(open.count, 'recording')}`,
            request: () => post('/api/reprocess', {...open.target, actions: ['rest']}),
            onEnd: () => onChanged?.(),
            done: j => {
              let s = reprocessSummary(j.result || {});
              return s ? `Done: ${s}` : undefined;
            }
          })}>
          Only the parts their lines don’t cover yet are transcribed, whoever speaks in them, and merged in. The lines
          already there and your corrections stay as they are, and each transcript keeps a version from before. Those
          with no transcript yet are left as they are.
        </AlertDialog>
      )}
      {open?.kind === 'forget' && (
        <AlertDialog
          variant="destructive"
          title={`Forget ${plural(open.count, 'recording')}?`}
          primaryActionLabel="Forget"
          onPrimaryAction={async () => {
            try {
              let r = await post('/api/forget', {...open.target, confirm: true});
              ToastQueue.positive(`Forgot ${plural(r.removed ?? open.count, 'recording')}`, {timeout: 5000});
              onChanged?.();
            } catch (e: any) {
              ToastQueue.negative(e.message);
            }
          }}>
          They leave the catalogue: transcripts, speakers, edits and AI notes go. The audio files and the transcripts
          next to them stay where they are; running Fusion on them again brings them back.
        </AlertDialog>
      )}
    </DialogContainer>
  );
  return {open: (kind: Kind, target: Target, count: number) => setOpen({kind, target, count}), dialogs};
}

const FORMATS: [string, string][] = [
  ['txt', 'Plain text'], ['dialog', 'Dialogue (who said what)'], ['srt', 'Subtitles (SRT)'], ['vtt', 'Subtitles (WebVTT)'],
  ['md', 'Markdown'], ['pdf', 'PDF'], ['json', 'JSON (everything)'], ['notes', 'AI notes']
];

function ExportDialog({target, count}: {target: Target; count: number}) {
  let [formats, setFormats] = useState<string[]>(['txt', 'pdf']);
  let [audio, setAudio] = useState('none');
  let [title, setTitle] = useState('Fusion export');
  let [busy, setBusy] = useState(false);
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">Export {plural(count, 'recording')}</Heading>
          <Content>
            <Form onSubmit={e => e.preventDefault()}>
              <CheckboxGroup label="Transcripts as" value={formats} onChange={setFormats}>
                {FORMATS.map(([id, label]) => <Checkbox key={id} value={id}>{label}</Checkbox>)}
              </CheckboxGroup>
              <RadioGroup label="Audio" value={audio} onChange={setAudio} orientation="horizontal">
                <Radio value="none">None</Radio>
                <Radio value="original">Original files</Radio>
                <Radio value="wav">WAV</Radio>
              </RadioGroup>
              <TextField label="Name" value={title} onChange={setTitle} />
            </Form>
            <BackgroundNote />
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button
              variant="accent"
              isPending={busy}
              isDisabled={!formats.length && audio === 'none'}
              onPress={async () => {
                setBusy(true);
                let id = await runInBackground({
                  title: `Exporting ${plural(count, 'recording')}`,
                  request: () => post('/api/export', {...target, formats, audio, title}),
                  done: j => j.result?.url ? {
                    text: `Export ready: ${j.result.name}`,
                    action: {label: 'Download', run: () => download(j.result.url, j.result.name)}
                  } : undefined
                });
                setBusy(false);
                if (id) {
                  close();
                }
              }}>
              Export
            </Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

/** Under a dialog whose action runs in the background: say so, so nobody waits for it. */
function BackgroundNote() {
  return (
    <p className={style({font: 'body-xs', color: 'neutral-subdued', marginTop: 16, marginBottom: 0})}>
      It runs in the background: this closes at once, and its progress and Stop are under Jobs, top right.
    </p>
  );
}

function AddToCollectionDialog({target, count, onDone}: {target: Target; count: number; onDone?: () => void}) {
  let cols = useApi<Collection[]>('/api/collections');
  let [mode, setMode] = useState<'existing' | 'new'>('existing');
  let [cid, setCid] = useState<number | null>(null);
  let [name, setName] = useState('');
  let [description, setDescription] = useState('');
  let [error, setError] = useState('');
  let [busy, setBusy] = useState(false);
  let hasAny = !!cols.data?.length;
  let effective = hasAny ? mode : 'new';
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">Add {plural(count, 'recording')} to a collection</Heading>
          <Content>
            <Form onSubmit={e => e.preventDefault()}>
              {hasAny && (
                <SegmentedControl aria-label="Which collection" selectedKey={mode} onSelectionChange={k => setMode(k as any)}>
                  <SegmentedControlItem id="existing">A collection you have</SegmentedControlItem>
                  <SegmentedControlItem id="new">A new collection</SegmentedControlItem>
                </SegmentedControl>
              )}
              {effective === 'existing' ? (
                <Picker label="Collection" items={cols.data || []} value={cid} onChange={k => setCid(k as number)} placeholder="Choose one">
                  {c => <PickerItem id={c.id} textValue={c.name}>{c.name}</PickerItem>}
                </Picker>
              ) : (
                <>
                  <TextField label="Name" value={name} onChange={setName} isRequired autoFocus />
                  <TextArea label="What it's for (optional)" value={description} onChange={setDescription} />
                </>
              )}
            </Form>
            <ErrorNote error={error} />
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button
              variant="accent"
              isPending={busy}
              isDisabled={effective === 'existing' ? cid == null : !name.trim()}
              onPress={async () => {
                setBusy(true);
                setError('');
                try {
                  let id: number;
                  if (effective === 'existing') {
                    let r = await post(`/api/collections/${cid}/items`, {...target, action: 'add'});
                    id = r.collection.id;
                    ToastQueue.positive(`Added ${plural(r.added, 'recording')} to ${r.collection.name}`, {
                      timeout: 6000, actionLabel: 'Open', onAction: () => navigate(`/collections/${id}`), shouldCloseOnAction: true
                    });
                  } else {
                    let r = await post('/api/collections', {...target, name: name.trim(), description});
                    id = r.id;
                    ToastQueue.positive(`Made ${r.name} with ${plural(r.members, 'recording')}`, {
                      timeout: 6000, actionLabel: 'Open', onAction: () => navigate(`/collections/${id}`), shouldCloseOnAction: true
                    });
                  }
                  collectionsChanged();
                  onDone?.();
                  close();
                } catch (e: any) {
                  setError(e.message);
                } finally {
                  setBusy(false);
                }
              }}>
              Add
            </Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

const BUILT_IN = [
  {name: 'language', label: 'Language', type: 'choice', options: {choices: ['roman-urdu', 'english', 'urdu', 'mixed']}},
  {name: 'date', label: 'Recorded on', type: 'date', options: {}},
  {name: 'description', label: 'Description', type: 'longtext', options: {}},
  {name: 'notes', label: 'Notes', type: 'longtext', options: {}}
];

function EditDialog({target, count, onDone}: {target: Target; count: number; onDone?: () => void}) {
  let fields = useApi<{fields: any[]}>('/api/fields');
  let all = [...BUILT_IN, ...(fields.data?.fields || []).map(f => ({...f, label: f.label, custom: true}))];
  let [name, setName] = useState<string>('language');
  let [value, setValue] = useState<any>(null);
  let [busy, setBusy] = useState(false);
  let f = all.find(x => x.name === name) || BUILT_IN[0];
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">Set a detail on {plural(count, 'recording')}</Heading>
          <Content>
            <Form onSubmit={e => e.preventDefault()}>
              <Picker label="Detail" value={name} onChange={k => {
                setName(String(k));
                setValue(null);
              }}>
                {all.map(x => <PickerItem key={x.name} id={x.name}>{x.label}</PickerItem>)}
              </Picker>
              <FieldInput f={f} value={value} onChange={setValue} label="Value (empty clears it)" />
            </Form>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isPending={busy} onPress={async () => {
              setBusy(true);
              try {
                let body = (f as any).custom ? {...target, fields: {[f.name]: value}} : {...target, [f.name]: value};
                let r = await post('/api/meta', body);
                ToastQueue.positive(`Set ${f.label} on ${plural(r.count, 'recording')}`, {timeout: 4000});
                onDone?.();
                close();
              } catch (e: any) {
                ToastQueue.negative(e.message);
              } finally {
                setBusy(false);
              }
            }}>Set it</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

const ACTIONS: [string, string, string][] = [
  ['files', 'Rewrite the files next to them', 'Transcripts, subtitles and dialogue files get the current speaker names and edits.'],
  ['voices', 'Match voices again', 'Speakers are compared with the named voices again (after you name or rename people).'],
  ['waveforms', 'Make waveforms', 'For the player and the result lists.'],
  ['summary', 'Write AI summaries', 'A summary for each, saved with its AI notes (uses the AI provider).'],
  ['emotions', 'Listen for emotions and sounds', 'SenseVoice marks each line happy, sad, angry... and laughter, music, crying (downloads 240 MB once).'],
  ['rest', 'Transcribe the rest', 'Only the parts their lines don’t cover yet (left out by voice rules), merged in; the lines already there and their corrections stay.'],
  ['transcribe', 'Transcribe again', 'Runs whisper again on the audio, replacing the transcript (edits are kept in its history).']
];

// The knowledge graph of the recordings picked: refined with AI (what words and rules can't tell: what kind of thing
// a name is, typed relations, each with the words that say so), or built again from words, rules and DBpedia.
function GraphDialog({target, count, onDone}: {target: Target; count: number; onDone?: () => void}) {
  let [how, setHow] = useState<string>('refine');
  let status = useApi<{ai: boolean; dbpedia_mode: string}>('/api/graph/status');
  let [busy, setBusy] = useState(false);
  let noAi = how === 'refine' && status.data && !status.data.ai;
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">Graph of {plural(count, 'recording')}</Heading>
          <Content>
            <RadioGroup label="How" value={how} onChange={setHow}>
              <Radio value="refine">
                <span className={style({display: 'flex', flexDirection: 'column'})}>
                  <span>Refine with AI</span>
                  <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>What kind of thing each name is, and how they’re connected (“works at”, “is the parent of”), each with the words that say so. Uses the AI provider.</span>
                </span>
              </Radio>
              <Radio value="build">
                <span className={style({display: 'flex', flexDirection: 'column'})}>
                  <span>Build again from words, rules and DBpedia</span>
                  <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>People, places, dates, occasions and names, from the lines and the recordings’ details. No AI.</span>
                </span>
              </Radio>
            </RadioGroup>
            {noAi && <NeedsAI tone="negative">AI isn’t set up yet.</NeedsAI>}
            <BackgroundNote />
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isPending={busy} isDisabled={!!noAi}
              onPress={async () => {
                setBusy(true);
                let refine = how === 'refine';
                let id = await runInBackground({
                  title: `${refine ? 'Refining the graph of' : 'Building the graph of'} ${plural(count, 'recording')}`,
                  request: () => post(refine ? '/api/graph/refine' : '/api/graph/build', {...target, force: true}),
                  onEnd: () => onDone?.(),
                  done: j => {
                    let r = j.result || {};
                    return {
                      text: refine
                        ? `Refined ${plural(r.recordings ?? 0, 'recording')}: ${plural(r.entities ?? 0, 'name')}, ${plural(r.relations ?? 0, 'connection')}`
                          + (r.dropped ? `; ${r.dropped} left out (their words weren’t in the lines)` : '') + (r.failed?.length ? `; ${r.failed.length} failed` : '')
                        : `Built ${plural(r.built ?? 0, 'recording')}` + (r.linked ? `, ${r.linked} linked to DBpedia` : ''),
                      action: {label: 'Open the graph', run: () => navigate('/graph')}
                    };
                  }
                });
                setBusy(false);
                if (id) {
                  close();
                }
              }}>
              {how === 'refine' ? 'Refine' : 'Build'}
            </Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

function ReprocessDialog({target, count, onDone}: {target: Target; count: number; onDone?: () => void}) {
  let [actions, setActions] = useState<string[]>(['voices', 'files']);
  let [onlyStale, setOnlyStale] = useState(true);
  let [prep, setPrep] = useState<Prep | null>(null);
  let [minSim, setMinSim] = useState(0.62);
  let [busy, setBusy] = useState(false);
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">Re-process {plural(count, 'recording')}</Heading>
          <Content>
            <Form onSubmit={e => e.preventDefault()}>
              <CheckboxGroup label="Do" value={actions} onChange={setActions}>
                {ACTIONS.map(([id, label, help]) => (
                  <Checkbox key={id} value={id}>
                    <span className={style({display: 'flex', flexDirection: 'column'})}>
                      <span>{label}</span>
                      <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>{help}</span>
                    </span>
                  </Checkbox>
                ))}
              </CheckboxGroup>
              {actions.includes('files') && (
                <Switch isSelected={onlyStale} onChange={setOnlyStale}>
                  Rewrite files only where speakers changed since they were written
                </Switch>
              )}
              {actions.includes('voices') && (
                <Slider label="How alike a voice must be to match" minValue={0.5} maxValue={0.9} step={0.01} value={minSim} onChange={setMinSim}
                  formatOptions={{style: 'percent'}} />
              )}
              {actions.includes('transcribe') && (
                <PrepOptions value={prep} onChange={setPrep} />
              )}
            </Form>
            <BackgroundNote />
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isPending={busy} isDisabled={!actions.length}
              onPress={async () => {
                setBusy(true);
                let id = await runInBackground({
                  title: `Re-processing ${plural(count, 'recording')}`,
                  request: () => post('/api/reprocess', {...target, actions, only_stale: actions.includes('files') && onlyStale, min_sim: minSim, prep: actions.includes('transcribe') ? prep || undefined : undefined}),
                  onEnd: () => onDone?.(),
                  done: j => {
                    let s = reprocessSummary(j.result || {});
                    return s ? `Re-processed: ${s}` : undefined;
                  }
                });
                setBusy(false);
                if (id) {
                  close();
                }
              }}>
              Start
            </Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

/** What a re-process did, in words. */
export function reprocessSummary(r: any) {
  return [
    r.voices && `${plural(r.voices.named ?? 0, 'speaker')} matched to a voice`,
    r.files && `${plural(r.files.rewritten ?? 0, 'recording')}' files rewritten`,
    r.waveforms && `${plural(r.waveforms.waveforms ?? 0, 'waveform')} made`,
    r.summary && `summaries: ${r.summary.made}`,
    r.emotions && `${plural(r.emotions.recordings ?? 0, 'recording')} listened to`,
    r.rest && `the rest of ${plural(r.rest.recordings ?? 0, 'recording')} transcribed${r.rest.code ? ` (exit ${r.rest.code})` : ''}`,
    r.transcribe && `transcription finished (exit ${r.transcribe.code})`
  ].filter(Boolean).join('; ');
}
