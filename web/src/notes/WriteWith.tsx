// What a small model on this computer can do with a note's words (POST /api/write, ADR-179): a summary, its key points,
// or a proofread, put in the note or copied. The note itself changes only when you press.
import {useEffect, useRef, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {type Job, type Model, type Piece, streamed} from '../make/Rewrite';
import type {Mounted} from './editor';
import {failed} from './model';

export const JOBS: Record<Job, {name: string; done: string}> = {
  short: {name: 'Summary', done: 'Summary'}, points: {name: 'Key points', done: 'Key points'}, proofread: {name: 'Proofread', done: ''}
};

export function WriteWith({job, page}: {job: Job; page: Mounted}) {
  let [out, setOut] = useState<{text: string; pieces?: Piece[]; done?: boolean}>({text: ''});
  let [by, setBy] = useState<Model | null>(null);
  let [error, setError] = useState('');
  let [tries, setTries] = useState(0);
  let words = useRef(page.words());
  useEffect(() => {
    let end = new AbortController();
    setError('');
    setOut({text: ''});
    if (!words.current.trim()) {
      setError('There are no words in this note yet.');
      return;
    }
    streamed('/api/write', {job, text: words.current}, end.signal, v => {
      if (v.type === 'model') {
        setBy(v.model || null);
      } else if (v.type === 'text') {
        setOut(o => ({text: o.text + v.text}));
      } else if (v.type === 'restart') {
        setOut({text: ''});
      } else if (v.type === 'end') {
        v.status === 'done' ? setOut({text: v.text || '', pieces: v.pieces, done: true}) : setError(v.message || 'It stopped before it was done. Try again.');
      }
    }).catch(e => !end.signal.aborted && setError(e?.message || String(e)));
    return () => end.abort();
  }, [job, tries]);
  let changed = out.pieces?.some(p => p.kind !== 'same');
  let put = async (where: 'start' | 'end', close: () => void) => {
    try {
      await page.write(`## ${JOBS[job].done}\n\n${out.text}\n`, where);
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
            {error ? <p role="alert">{error}</p> : (
              <pre className="fu-writeout" aria-busy={!out.done} tabIndex={0} aria-label="What came out">
                {out.pieces && changed ? out.pieces.map((p, i) => (p.kind === 'same' ? <span key={i}>{p.text}</span> : p.kind === 'in' ? <ins key={i}>{p.text}</ins> : <del key={i}>{p.text}</del>))
                  : out.text || 'Reading the note. The first time, the model downloads.'}
              </pre>
            )}
            <p className="fu-muted" role="status">
              {error ? '' : !out.done ? 'Writing' : job === 'proofread' ? (changed ? 'What was put in is underlined, what was taken out is crossed out.' : 'Nothing to put right.') : 'A small model can get a detail wrong: check names and numbers.'}
              {by && !error ? ` ${by.name}${by.local ? ', on this computer.' : ', not on this computer.'}` : ''}
            </p>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Close</Button>
            {error && words.current.trim() ? <Button variant="accent" onPress={() => setTries(t => t + 1)}>Try again</Button> : null}
            {out.done ? <Button variant="secondary" onPress={() => void navigator.clipboard.writeText(out.text).then(() => ToastQueue.positive('Copied', {timeout: 2000}), failed)}>Copy</Button> : null}
            {out.done && job !== 'proofread' ? <Button variant="secondary" onPress={() => void put('end', close)}>Put at the end</Button> : null}
            {out.done && job !== 'proofread' ? <Button variant="accent" onPress={() => void put('start', close)}>Put at the top</Button> : null}
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
