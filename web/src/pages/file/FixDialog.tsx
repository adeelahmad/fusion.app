// AI fixes recognition mistakes in some lines (or all of them), in their own language unless you pick
// another; you review every change and apply the ones you want. Applied changes are one step in History.
import {useMemo, useState} from 'react';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Content} from '@react-spectrum/s2/Content';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Button} from '@react-spectrum/s2/Button';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {Form} from '@react-spectrum/s2/Form';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post} from '../../api';
import {clock, plural} from '../../format';
import {useJob} from '../../jobs';
import {JobProgress} from '../../components/bits';
import {ErrorNote} from '../../components/Page';

interface Proposal {
  idx: number;
  t0: number;
  speaker: string | null;
  old: string;
  new: string;
}

/** Words that changed, marked: removed struck through, added underlined. */
function Diff({a, b}: {a: string; b: string}) {
  let x = a.split(/(\s+)/);
  let y = b.split(/(\s+)/);
  // longest common subsequence over words (lines are short)
  let n = x.length;
  let m = y.length;
  let dp: number[][] = Array.from({length: n + 1}, () => new Array(m + 1).fill(0));
  for (let i = n - 1; i >= 0; i--) {
    for (let j = m - 1; j >= 0; j--) {
      dp[i][j] = x[i] === y[j] ? dp[i + 1][j + 1] + 1 : Math.max(dp[i + 1][j], dp[i][j + 1]);
    }
  }
  let out: {t: string; k: 'same' | 'del' | 'add'}[] = [];
  let i = 0;
  let j = 0;
  while (i < n && j < m) {
    if (x[i] === y[j]) {
      out.push({t: x[i++], k: 'same'});
      j++;
    } else if (dp[i + 1][j] >= dp[i][j + 1]) {
      out.push({t: x[i++], k: 'del'});
    } else {
      out.push({t: y[j++], k: 'add'});
    }
  }
  while (i < n) {
    out.push({t: x[i++], k: 'del'});
  }
  while (j < m) {
    out.push({t: y[j++], k: 'add'});
  }
  return (
    <span className={style({font: 'body', overflowWrap: 'anywhere'})}>
      {out.map((p, k) => p.k === 'same' ? <span key={k}>{p.t}</span> :
        p.k === 'del' ? <del key={k} className={style({color: 'negative-1000', textDecoration: 'line-through'})}>{p.t}</del> :
          <ins key={k} className={style({color: 'positive-1000', textDecoration: 'underline'})}>{p.t}</ins>)}
    </span>
  );
}

export function FixDialog({fileId, lines, count, onApplied}: {fileId: number; lines: number[] | null; count: number; onApplied: () => void}) {
  let [language, setLanguage] = useState('same');
  let [instructions, setInstructions] = useState('');
  let [keep, setKeep] = useState<Set<number>>(new Set());
  let [busy, setBusy] = useState(false);
  let [error, setError] = useState('');
  let job = useJob(j => {
    if (j.status === 'done') {
      setKeep(new Set((j.result?.proposals || []).map((p: Proposal) => p.idx)));
    }
  });
  let proposals: Proposal[] = useMemo(() => job.result?.proposals || [], [job.result]);
  let reviewing = job.status === 'done';

  return (
    <Dialog size="XL">
      {({close}) => (
        <>
          <Heading slot="title">{reviewing ? `Review ${plural(proposals.length, 'change')}` : `Fix ${lines ? plural(count, 'line') : 'the whole transcript'} with AI`}</Heading>
          <Content>
            {!reviewing && (
              <Form onSubmit={e => e.preventDefault()}>
                <p className={style({font: 'body', margin: 0})}>
                  The AI corrects words the recogniser misheard, using the lines around them. Nothing changes until you
                  apply it, and applied changes can be undone or reverted from History.
                </p>
                <Picker label="Language of the fixed lines" value={language} onChange={k => setLanguage(String(k))} isDisabled={job.running}>
                  <PickerItem id="same">Keep each line's language</PickerItem>
                  <PickerItem id="roman-urdu">Roman Urdu</PickerItem>
                  <PickerItem id="urdu">Urdu script</PickerItem>
                  <PickerItem id="english">English (translate)</PickerItem>
                </Picker>
                <TextArea label="Anything it should know (optional)" value={instructions} onChange={setInstructions} isDisabled={job.running}
                  description="Names and terms to spell a certain way, such as “John Foo, Barton Marina, invoice”" />
              </Form>
            )}
            <div className={style({marginTop: 12})}>
              {!reviewing && <JobProgress job={job} title="Fixing" onCancel={job.cancel} />}
            </div>
            {reviewing && !proposals.length && <p className={style({font: 'body'})}>The AI found nothing to change.</p>}
            {reviewing && proposals.length > 0 && (
              <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
                <div className={style({display: 'flex', gap: 12})}>
                  <Button size="S" variant="secondary" onPress={() => setKeep(new Set(proposals.map(p => p.idx)))}>Keep all</Button>
                  <Button size="S" variant="secondary" onPress={() => setKeep(new Set())}>Keep none</Button>
                </div>
                {proposals.map(p => (
                  <div key={p.idx} className={style({display: 'grid', gridTemplateColumns: ['auto', 'auto', '1fr'], gap: 12, alignItems: 'start', paddingY: 8, borderBottomWidth: 1, borderStyle: 'solid', borderColor: 'gray-200'})}>
                    <Checkbox aria-label={`Keep the change at ${clock(p.t0)}`} isSelected={keep.has(p.idx)} onChange={on => setKeep(k => {
                      let next = new Set(k);
                      if (on) {
                        next.add(p.idx);
                      } else {
                        next.delete(p.idx);
                      }
                      return next;
                    })} />
                    <span className={style({font: 'code-xs', color: 'neutral-subdued', paddingTop: 4})}>{clock(p.t0)}{p.speaker ? ` ${p.speaker}` : ''}</span>
                    <Diff a={p.old} b={p.new} />
                  </div>
                ))}
              </div>
            )}
            <ErrorNote error={error} />
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            {reviewing ? (
              <Button variant="accent" isPending={busy} isDisabled={!keep.size} onPress={async () => {
                setBusy(true);
                try {
                  let changes = proposals.filter(p => keep.has(p.idx)).map(p => ({idx: p.idx, text: p.new}));
                  let r = await post(`/api/files/${fileId}/apply`, {changes, source: 'ai', label: 'AI fix'});
                  ToastQueue.positive(`Applied ${plural(r.changed, 'change')}`, {timeout: 5000});
                  onApplied();
                  close();
                } catch (e: any) {
                  setError(e.message);
                } finally {
                  setBusy(false);
                }
              }}>Apply {plural(keep.size, 'change')}</Button>
            ) : (
              <Button variant="accent" isPending={job.running}
                onPress={() => job.start(() => post(`/api/files/${fileId}/ai-fix`, {lines, language, instructions}))}>
                Fix
              </Button>
            )}
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
