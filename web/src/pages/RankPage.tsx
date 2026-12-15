// /rank - Which passage answers? (ADR-119): a question, and the passages search by meaning found for it stacked one
// above another (the passage it was asked about among them, not marked); pick the one that answers it best, or none.
// Each pick is a row of the Reranking dataset: the question, the passage picked and the ones not picked.
// Questions come from a recording's or file's Questions tab (Rank passages), from "Put up my questions" here, or typed.
import {Button} from '@react-spectrum/s2/Button';
import {Link} from '@react-spectrum/s2/Link';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {useEffect, useState} from 'react';
import {post, useApi} from '../api';
import {ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';
import {plural} from '../format';
import {navigate} from '../router';
import {resourceHref} from '../resources/model';

interface Cand {
  ref: string;
  text: string;
  resource: string | null;
  recording: string | null;
  score: number;
  own: boolean;
}

interface Rank {
  id: number;
  question: number | null;
  query: string;
  answer: string | null;
  candidates: Cand[];
  picked: number | null;
  state: string;
  version: number;
}

interface Next {
  ranks: Rank[];
  counts: {waiting: number; answered: number; none: number; skipped: number};
}

const muted = style({font: 'body-sm', color: 'neutral-subdued', margin: 0});
const stack = style({listStyleType: 'none', margin: 0, padding: 0, display: 'flex', flexDirection: 'column', gap: 8});
const option = style({
  display: 'grid', gridTemplateColumns: ['auto', '1fr'], gap: 12, alignItems: 'start', width: 'full', textAlign: 'start',
  padding: 12, borderRadius: 'lg', borderWidth: 2, borderStyle: 'solid', cursor: 'pointer', font: 'body',
  borderColor: 'gray-300', backgroundColor: 'layer-1', color: 'neutral'
});
const key = style({font: 'heading-sm', color: 'accent', minWidth: 24});

function where(c: Cand) {
  let href = c.recording ? `/file/${c.recording.slice(1)}` : c.resource ? resourceHref(c.resource) : null;
  return href ? <Link href={href} target="_blank">{c.recording || c.resource}</Link> : null;
}

export default function RankPage() {
  let next = useApi<Next>('/api/facts/ranks?n=1');
  let [last, setLast] = useState<number | null>(null);
  let [busy, setBusy] = useState(false);
  let [typed, setTyped] = useState('');
  let rank = next.data?.ranks[0] || null;

  let say = async (id: number, body: {pick?: number | null; skip?: boolean}) => {
    setBusy(true);
    try {
      await post(`/api/facts/ranks/${id}/pick`, body);
      next.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  let pick = (k: number) => {
    if (rank && !busy && (k === -1 || k < rank.candidates.length)) {
      setLast(rank.id);
      say(rank.id, {pick: k});
    }
  };
  let skip = () => {
    if (rank && !busy) {
      setLast(rank.id);
      say(rank.id, {skip: true});
    }
  };
  let undo = () => {
    if (last != null && !busy) {
      say(last, {pick: null});
      setLast(null);
    }
  };
  let putUp = async (body: object) => {
    try {
      let r = await post<{made: number; alone: number}>('/api/facts/ranks', body);
      ToastQueue.positive(r.made ? `${plural(r.made, 'question')} to rank` : 'No other passages were found to compare with', {timeout: 4000});
      next.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 8000});
    }
  };
  let save = async () => {
    try {
      let r = await post<{added: number; dropped: number}>('/api/facts/ranks/dataset', {});
      ToastQueue.positive(`Reranking: ${plural(r.added, 'row')} added${r.dropped ? `, ${r.dropped} changed` : ''}`, {
        timeout: 8000, actionLabel: 'Open', shouldCloseOnAction: true, onAction: () => navigate('/datasets/reranking')
      });
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };

  // 1 to 5 pick, 0 or N none of them, Space skips, Z or Backspace undoes
  useEffect(() => {
    let onKey = (e: KeyboardEvent) => {
      let t = e.target as HTMLElement | null;
      if (e.metaKey || e.ctrlKey || e.altKey || (t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable))) {
        return;
      }
      let k = e.key.toLowerCase();
      // Space on a focused button presses that button
      if (k === ' ' && t && (t.tagName === 'BUTTON' || t.tagName === 'A')) {
        return;
      }
      let act: (() => void) | null = /^[1-9]$/.test(k) ? () => pick(Number(k) - 1)
        : k === '0' || k === 'n' ? () => pick(-1)
        : k === ' ' ? skip
        : k === 'z' || k === 'backspace' ? undo
        : null;
      if (act) {
        e.preventDefault();
        act();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  });

  let c = next.data?.counts;
  return (
    <Page width="reading">
      <PageHeader title="Which passage answers?"
        description="A question, and the passages search by meaning found for it. Pick the one that answers it best. Your picks make the Reranking dataset."
        actions={<Button variant="secondary" onPress={save} isDisabled={!c?.answered}>Save as dataset</Button>} />
      <ErrorNote error={next.error} onRetry={next.reload} />
      {c && <p className={muted} role="status">{`${c.waiting} waiting · ${c.answered} picked · ${c.none} with none · ${c.skipped} skipped`}</p>}
      <Section label="Pick" attn="high">
        {next.loading && !next.data ? <Loading /> : !rank ? (
          <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
            <p className={muted}>Nothing waiting. Put up the questions Fusion found in your recordings and files, or type one.</p>
            <div><Button variant="accent" onPress={() => putUp({resources: [], questions: [], all: true})}>Put up my questions</Button></div>
          </div>
        ) : (
          <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
            <h2 className={style({font: 'heading', margin: 0})}>{rank.query}</h2>
            {rank.answer && <p className={muted}>{`Its answer: ${rank.answer}`}</p>}
            <ol className={stack} aria-label="Passages">
              {rank.candidates.map((cand, k) => (
                <li key={cand.ref + k}>
                  <button type="button" className={option} onClick={() => pick(k)} disabled={busy}
                    aria-label={`Passage ${k + 1}: ${cand.text.slice(0, 120)}`}>
                    <span className={key} aria-hidden>{k + 1}</span>
                    <span className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
                      <span className={style({whiteSpace: 'pre-wrap'})}>{cand.text}</span>
                    </span>
                  </button>
                  <p className={muted}>{where(cand)}</p>
                </li>
              ))}
            </ol>
            <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
              <Button variant="secondary" onPress={() => pick(-1)} isDisabled={busy}>None of them (0)</Button>
              <Button variant="secondary" fillStyle="outline" onPress={skip} isDisabled={busy}>Skip (Space)</Button>
              <Button variant="secondary" fillStyle="outline" onPress={undo} isDisabled={busy || last == null}>Undo (Z)</Button>
            </div>
            <p className={muted}>Keys: 1 to {rank.candidates.length} pick, 0 or N none of them, Space skips, Z undoes.</p>
          </div>
        )}
      </Section>
      <Section title="Ask your own" description="Type a question: the passages nearest to it are put up to rank.">
        <form className={style({display: 'flex', gap: 8, alignItems: 'end', flexWrap: 'wrap'})} onSubmit={e => {
          e.preventDefault();
          if (typed.trim()) {
            putUp({query: typed.trim()});
            setTyped('');
          }
        }}>
          <TextField label="Question" value={typed} onChange={setTyped} styles={style({flexGrow: 1, minWidth: 240})} />
          <Button type="submit" variant="secondary" isDisabled={!typed.trim()}>Put up</Button>
        </form>
      </Section>
    </Page>
  );
}
