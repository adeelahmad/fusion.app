// What a small model on this computer can do with a note's words (POST /api/write, ADR-179): a summary, its key points,
// or a proofread, put in the note or copied. The note itself changes only when you press.
import {useEffect, useRef, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {Markdown} from '../components/Markdown';
import {type Job, type Model, type Piece, streamed} from '../make/Rewrite';
import type {Mounted} from './editor';
import {failed} from './model';

export const JOBS: Record<Job, {name: string; done: string}> = {
  short: {name: 'Summary', done: 'Summary'}, points: {name: 'Key points', done: 'Key points'}, proofread: {name: 'Proofread', done: ''}
};

export interface Writing {
  out: {
    text: string; pieces?: Piece[]; done?: boolean;
    /** Sentences that aren't in the note, and the text with them marked. */
    own?: string[]; marked?: string;
    /** How many sentences got the note wrong, and are its own words now. */
    swapped?: number;
    /** Why there's nothing. */
    note?: string;
  }; by: Model | null; error: string;
  /** Something was put right. */
  changed: boolean; again: () => void;
}

/** A job of /api/write done as the dialog opens; closing it stops the work. */
export function useWriting(body: {job: string; text: string; language?: string; ask?: string}): Writing {
  let [out, setOut] = useState<Writing['out']>({text: ''});
  let [by, setBy] = useState<Model | null>(null);
  let [error, setError] = useState('');
  let [tries, setTries] = useState(0);
  let what = useRef(body);
  useEffect(() => {
    let end = new AbortController();
    setError('');
    setOut({text: ''});
    if (!what.current.text.trim()) {
      setError('There are no words in this note yet.');
      return;
    }
    let ended = false;
    streamed('/api/write', what.current, end.signal, v => {
      if (v.type === 'model') {
        setBy(v.model || null);
      } else if (v.type === 'text') {
        setOut(o => ({text: o.text + v.text}));
      } else if (v.type === 'restart') {
        setOut({text: ''});
      } else if (v.type === 'end') {
        ended = true;
        v.status === 'done' ? setOut({text: v.text || '', pieces: v.pieces, own: v.own, marked: v.marked, swapped: v.swapped, note: v.note, done: true}) : setError(v.message || STOPPED);
      }
    }).then(() => !ended && !end.signal.aborted && setError(STOPPED), e => !end.signal.aborted && setError(e?.message || String(e)));
    return () => end.abort();
  }, [tries]);
  return {out, by, error, changed: !!out.pieces?.some(p => p.kind !== 'same'), again: () => setTries(t => t + 1)};
}
const STOPPED = 'It stopped before it was done. Try again.';

/** What's written so far; of a proofread, what was put in and taken out. */
export function WrittenOut({w}: {w: Writing}) {
  if (w.out.done && w.out.note && !w.error) {
    return <p>{w.out.note}</p>;
  }
  if (w.out.done && !w.out.pieces && !w.error) {
    return <div className="fu-writeout" tabIndex={0} role="group" aria-label="What came out"><Markdown text={w.out.text} /></div>;
  }
  return w.error ? <p role="alert">{w.error}</p> : (
    <pre className="fu-writeout" aria-busy={!w.out.done} tabIndex={0} aria-label="What came out">
      {w.out.pieces && w.changed ? w.out.pieces.map((p, i) => (p.kind === 'same' ? <span key={i}>{p.text}</span> : p.kind === 'in' ? <ins key={i}>{p.text}</ins> : <del key={i}>{p.text}</del>))
        : w.out.text || 'Reading it. The first time, the model downloads.'}
    </pre>
  );
}

/** Which model wrote it, and what to look out for. */
export function ByModel({w, proof, found}: {w: Writing; proof: boolean; found?: boolean}) {
  return (
    <p className="fu-muted" role="status">
      {w.error ? '' : !w.out.done ? 'Writing' : proof ? (w.changed ? 'What was put in is underlined, what was taken out is crossed out.' : 'Nothing to put right.') : found ? (w.out.note ? '' : 'Each one is a line of your note. One can be missed, so look through your note too.') : w.out.note ? '' : 'A model can get a detail wrong: check names and numbers.'}
      {w.by && !w.error ? ` ${w.by.name}${w.by.local ? ', on this computer.' : ', not on this computer.'}` : ''}
    </p>
  );
}

/** What in it isn't from the note, and what was put right, once it's written. */
export function NotInNote({w}: {w: Writing}) {
  let {own, swapped, done} = w.out;
  if (!done || w.error || !(own?.length || swapped)) {
    return null;
  }
  return (
    <div className="fu-notin">
      {swapped ? <p>{swapped === 1 ? 'One sentence joined or changed what your note says. Your own words are there instead.' : `${swapped} sentences joined or changed what your note says. Your own words are there instead.`}</p> : null}
      {own?.length ? (
        <>
          <p>{own.length === 1 ? 'This isn’t in your note. It’s the AI’s own, and it’s marked when you put it in:' : 'These aren’t in your note. They’re the AI’s own, and they’re marked when you put them in:'}</p>
          <ul>{own.map((o, i) => <li key={i}>{o}</li>)}</ul>
        </>
      ) : null}
    </div>
  );
}

export function WriteWith({job, page}: {job: Job; page: Mounted}) {
  let w = useWriting({job, text: useRef(page.words()).current});
  let {out} = w;
  let put = async (where: 'start' | 'end', close: () => void) => {
    try {
      await page.write(`## ${JOBS[job].done}\n\n${out.marked || out.text}\n`, where);
      close();
      ToastQueue.positive(where === 'start' ? 'It’s at the top of the note' : 'It’s at the end of the note', {timeout: 3000});
    } catch (e) {
      failed(e);
    }
  };
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">{JOBS[job].name}</Heading>
          <Content>
            <WrittenOut w={w} />
            <NotInNote w={w} />
            <ByModel w={w} proof={job === 'proofread'} />
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Close</Button>
            {w.error ? <Button variant="accent" onPress={w.again}>Try again</Button> : null}
            {out.done ? <Button variant="secondary" onPress={() => void navigator.clipboard.writeText(out.text).then(() => ToastQueue.positive('Copied', {timeout: 2000}), failed)}>Copy</Button> : null}
            {out.done && job !== 'proofread' ? <Button variant="secondary" onPress={() => void put('end', close)}>Put at the end</Button> : null}
            {out.done && job !== 'proofread' ? <Button variant="accent" onPress={() => void put('start', close)}>Put at the top</Button> : null}
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
