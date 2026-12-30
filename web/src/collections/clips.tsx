// Clips (ADR-209): a moment of a recording kept under a name. A clip plays from its recording, from one second to
// another, and several play back to back, whatever recordings they're from.
import {useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {del, patch, post} from '../api';
import {clock, parseStamp} from '../format';
import type {Track} from '../player';
import {navigate} from '../router';
import {countsChanged} from '../shell/counts';

export interface Clip {
  id: number; ref: string; media_id: number; t0: number; t1: number; title: string; note: string; created: number;
  /** The recording's title, its file's name, its length and whether it has a picture. */
  recording: string; name: string; duration: number | null; has_video: boolean;
}

/** What the player plays for a clip: its recording, between two seconds. */
export const clipTrack = (c: Clip): Track => ({id: c.media_id, name: c.name, duration: c.duration, clip: {id: c.id, t0: c.t0, t1: c.t1, title: c.title}});
export const lengthOf = (c: {t0: number; t1: number}) => clock(Math.max(1, Math.round(c.t1 - c.t0)));

/** A moment as it's typed, to a tenth of a second. */
function stamp(t: number) {
  let tenths = Math.round(t * 10);
  return clock(Math.floor(tenths / 10)) + (tenths % 10 ? `.${tenths % 10}` : '');
}

const fields = style({display: 'flex', flexDirection: 'column', gap: 16});
const wide = style({width: 'full'});
const time = style({width: 208});
// (beside the box, not its label or what's wrong with it)
const beside = style({marginTop: 28});

/** A new clip, or one to change. `now`: where the player is, to start or end there. */
export function ClipForm({clip, media, t0, t1, now, onDone}: {clip?: Clip; media: number; t0: number; t1: number; now?: () => number; onDone?: (c: Clip) => void}) {
  let [from, setFrom] = useState(stamp(clip?.t0 ?? t0));
  let [to, setTo] = useState(stamp(clip?.t1 ?? t1));
  let [title, setTitle] = useState(clip?.title || '');
  let [note, setNote] = useState(clip?.note || '');
  let [error, setError] = useState('');
  let [busy, setBusy] = useState(false);
  let a = parseStamp(from);
  let b = parseStamp(to);
  let good = a != null && b != null && b > a;
  let row = {display: 'flex', gap: 8, alignItems: 'start'} as const;
  return (
    <Dialog size="S">
      {({close}) => {
        let save = async () => {
          if (!good || busy) {
            return;
          }
          setBusy(true);
          setError('');
          try {
            let body = {t0: a, t1: b, title: title.trim(), note: note.trim()};
            let made = clip ? await patch<Clip>(`/api/moments/${clip.id}`, body) : await post<Clip>('/api/moments', {media_id: media, ...body});
            countsChanged();
            close();
            onDone?.(made);
            if (!clip) {
              ToastQueue.positive(`Kept “${made.title}”`, {timeout: 6000, actionLabel: 'See clips', shouldCloseOnAction: true, onAction: () => navigate('/clips')});
            }
          } catch (e: any) {
            setError(e.message || String(e));
            setBusy(false);
          }
        };
        return (
          <>
            <Heading slot="title">{clip ? 'Change the clip' : 'Keep a clip'}</Heading>
            <Content>
              <form className={fields} noValidate onSubmit={e => {
                e.preventDefault();
                void save();
              }}>
                <TextField label="Name" styles={wide} value={title} onChange={setTitle} autoFocus description={clip ? undefined : 'Left empty, it’s called what’s said there.'} />
                <div style={row}>
                  <TextField label="Starts at" styles={time} validationBehavior="aria" value={from} onChange={setFrom} isInvalid={a == null} />
                  {now && <ActionButton styles={beside} aria-label="Start where the player is" onPress={() => setFrom(stamp(now()))}><Text>Now</Text></ActionButton>}
                </div>
                <div style={row}>
                  <TextField label="Ends at" styles={time} validationBehavior="aria" value={to} onChange={setTo} isInvalid={!good} errorMessage={a != null && b != null ? 'It ends after it starts.' : 'Minutes and seconds, such as 1:05.'} />
                  {now && <ActionButton styles={beside} aria-label="End where the player is" onPress={() => setTo(stamp(now()))}><Text>Now</Text></ActionButton>}
                </div>
                <TextField label="Note" styles={wide} value={note} onChange={setNote} />
                {/* (Enter in any box saves) */}
                <button type="submit" hidden />
              </form>
              {error && <p role="alert">{error}</p>}
            </Content>
            <ButtonGroup>
              <Button variant="secondary" onPress={close}>Cancel</Button>
              <Button variant="accent" isPending={busy} isDisabled={!good} onPress={() => void save()}>{clip ? 'Save' : 'Keep it'}</Button>
            </ButtonGroup>
          </>
        );
      }}
    </Dialog>
  );
}

/** Delete, with Undo (put back, it's a new clip: a collection it was in doesn't have it again). */
export async function deleteClip(c: Clip, after: () => void) {
  try {
    await del(`/api/moments/${c.id}`);
    countsChanged();
    after();
    ToastQueue.positive(`Deleted “${c.title}”. The recording is as it was.`, {timeout: 8000, actionLabel: 'Undo', shouldCloseOnAction: true,
      onAction: () => void post('/api/moments', {media_id: c.media_id, t0: c.t0, t1: c.t1, title: c.title, note: c.note}).then(() => {
        countsChanged();
        after();
      }, e => ToastQueue.negative(e.message))});
  } catch (e: any) {
    ToastQueue.negative(e.message || String(e));
  }
}
