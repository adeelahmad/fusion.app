// Passages picked for the speech dataset (from Search): each a line of a recording, its clip and the words whisper
// should hear in it. The words can be changed here (the cleaning step) before anything trains, and the transcript too
// when "Also change the transcript" is on (an ordinary edit, kept in its history). /api/tune/speech/picked.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Link} from '@react-spectrum/s2/Link';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Delete from '@react-spectrum/s2/icons/Delete';
import {del, patch, post} from '../api';
import {plural} from '../format';
import {PlayFrom} from '../components/bits';

export type Passage = {
  id: string;
  media_id: number;
  idx: number;
  t0: number;
  t1: number;
  text: string;
  heard: string;
  added: number;
  edited: number | null;
  recording: string | null;
};
export type Pick = {media_id: number; idx: number; name: string; t0: number};
export type Added = {added: string[]; updated: string[]; fixed: string[]; skipped: {id: string; why: string}[]; passages: Passage[]};

const secs = (p: Passage) => `${(p.t1 - p.t0).toFixed(1)} s`;

/** One passage: play its clip, change its words (Enter or leaving the box saves), leave it out (with undo). */
export function PassageRow({p, fix, onSaved, onRemoved}: {p: Passage; fix: boolean; onSaved?: (p: Passage) => void; onRemoved?: () => void}) {
  let [text, setText] = useState(p.text);
  let [busy, setBusy] = useState(false);
  let track = {id: p.media_id, name: p.recording || `#${p.media_id}`};
  let save = async () => {
    if (text.trim() === p.text || !text.trim()) {
      return;
    }
    setBusy(true);
    try {
      let r = await patch<{passage: Passage; fixed: boolean}>(`/api/tune/speech/picked/${encodeURIComponent(p.id)}`, {text, fix_transcript: fix});
      setText(r.passage.text);
      onSaved?.(r.passage);
      ToastQueue.positive(r.fixed ? 'Saved, and the transcript changed too' : 'Saved', {timeout: 3000});
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 8000});
    } finally {
      setBusy(false);
    }
  };
  let remove = async () => {
    try {
      let r = await del<{removed: Passage}>(`/api/tune/speech/picked/${encodeURIComponent(p.id)}`);
      onRemoved?.();
      ToastQueue.neutral('Left out of the dataset', {
        timeout: 8000, actionLabel: 'Undo', shouldCloseOnAction: true,
        onAction: () => post('/api/tune/speech/picked', {passages: [r.removed]}).then(() => onSaved?.(r.removed)).catch((e: any) => ToastQueue.negative(e.message))
      });
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 8000});
    }
  };
  return (
    <div className={style({display: 'flex', gap: 8, alignItems: 'end', minWidth: 0})}>
      <PlayFrom track={track} at={p.t0} />
      <TextField
        aria-label={`Words heard in ${track.name} at ${p.t0.toFixed(1)} s`}
        description={`${track.name}, ${secs(p)}${p.heard && p.heard !== text.trim() ? `. Whisper heard: ${p.heard}` : ''}`}
        value={text}
        onChange={setText}
        onBlur={save}
        onKeyDown={e => {
          if (e.key === 'Enter') {
            save();
          }
        }}
        isDisabled={busy}
        styles={style({flexGrow: 1, minWidth: 200})} />
      <ActionButton isQuiet aria-label="Leave out of the dataset" onPress={remove}><Delete /></ActionButton>
    </div>
  );
}

/** Lines picked (from Search) put in the dataset; the answer is what the dialog shows. */
export function addPicks(picks: Pick[]) {
  return post<Added>('/api/tune/speech/picked', {passages: picks.map(p => ({media_id: p.media_id, idx: p.idx}))});
}

/** The dialog Search opens once the lines are in the dataset: their words, to check and fix. */
export function CheckWordsDialog({res}: {res: Added}) {
  let [fix, setFix] = useState(false);
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">Check the words</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
              <p className={style({font: 'body', marginY: 0})}>
                {plural(res.added.length, 'passage')} added to the speech dataset{res.updated.length ? ` (${res.updated.length} already there)` : ''}.
                Each is the line's audio and these words: change any whisper got wrong (Enter saves), so the model learns them.
                Datasets › Fine-tune › Speech has them all.
              </p>
              {res.skipped.length > 0 && (
                <p className={style({font: 'body-sm', color: 'neutral-subdued', marginY: 0})}>
                  Left out: {res.skipped.map(s => s.why).join('; ')}.
                </p>
              )}
              <Checkbox isSelected={fix} onChange={setFix}>Also change the transcript when I change the words</Checkbox>
              {res.passages.map(p => <PassageRow key={p.id} p={p} fix={fix} />)}
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="accent" onPress={close}><Text>Done</Text></Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

/** On Datasets › Fine-tune › Speech: every passage picked, newest first. */
export function PickedList({passages, onChanged}: {passages: Passage[]; onChanged: () => void}) {
  let [fix, setFix] = useState(false);
  let [all, setAll] = useState(false);
  if (!passages.length) {
    return (
      <p className="fu-secdesc">
        No passages picked yet. In <Link href="/search">Search</Link>, tick the lines whose audio and words should teach whisper,
        then Add to speech dataset.
      </p>
    );
  }
  let shown = all ? passages : passages.slice(0, 20);
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      <Checkbox isSelected={fix} onChange={setFix}>Also change the transcript when I change the words</Checkbox>
      {shown.map(p => <PassageRow key={`${p.id}-${p.edited || p.added}`} p={p} fix={fix} onSaved={onChanged} onRemoved={onChanged} />)}
      {passages.length > shown.length && (
        <ActionButton isQuiet onPress={() => setAll(true)}><Text>Show all {passages.length}</Text></ActionButton>
      )}
    </div>
  );
}
