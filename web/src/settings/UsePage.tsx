// Settings › What you use (ADR-165): each feature with how often it's opened, used and goes wrong, counted on this
// computer and never sent; what worked for you marked as tested in one press; the counts as one file.
import {useState} from 'react';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {Button} from '@react-spectrum/s2/Button';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Switch} from '@react-spectrum/s2/Switch';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {del, get, post, put, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {downloadText} from '../download';
import {ago, day, plural} from '../format';
import {List, PlacePage, Row, State} from '../place/parts';

type How = 'use' | 'left' | 'wrong' | 'opened' | 'itself' | 'never';

interface Used {
  id: string;
  name: string;
  place: string;
  href: string | null;
  state: How;
  opened: number;
  used: number;
  wrong: number;
  lately: number;
  ran: number;
  ran_wrong: number;
  last: number | null;
  to_test: boolean;
  works: number | null;
  propose: 'yes' | 'failed' | 'started' | 'itself' | null;
}

interface UseStatus {
  on: boolean;
  forced_off: string | null;
  since: number | null;
  features: Used[];
}

const HOW: {id: How; label: string; about: string; empty: string}[] = [
  {id: 'use', label: 'In use', about: 'Used in the last 30 days', empty: 'Nothing yet. Use Fusion for a while, then come back.'},
  {id: 'left', label: 'Not lately', about: 'Used before, not in the last 30 days', empty: 'Nothing you used has been left alone for 30 days.'},
  {id: 'opened', label: 'Opened, not used', about: 'You looked at the page and did nothing there', empty: 'You used something on every page you opened.'},
  {id: 'wrong', label: 'Never worked', about: 'Tried, and it went wrong each time', empty: 'Nothing you tried failed every time.'},
  {id: 'itself', label: 'Runs by itself', about: 'Fusion does this for your files; you haven’t opened it', empty: 'Nothing has run by itself yet.'},
  {id: 'never', label: 'Never opened', about: 'You may not know it’s there', empty: 'You have opened everything.'}
];

/** Why one isn't ticked by itself. */
const UNSURE = {failed: 'Last try failed', started: 'Did it finish well?', itself: 'Ran by itself'};

/** What is known about one feature, in a line. */
function told(f: Used) {
  let parts = [
    f.used ? `Used ${plural(f.used, 'time')}` : '',
    f.opened && f.opened !== f.used ? `opened ${plural(f.opened, 'time')}` : '',
    f.wrong ? `went wrong ${plural(f.wrong, 'time')}` : '',
    f.ran ? `ran by itself ${plural(f.ran, 'time')}${f.ran_wrong ? `, ${f.ran_wrong.toLocaleString()} failed this month` : ''}` : '',
    f.last ? (ago(f.last) === 'just now' ? 'just now' : `last ${ago(f.last)}`) : ''
  ].filter(Boolean).join(' · ');
  return parts && parts[0].toUpperCase() + parts.slice(1);
}

export default function UsePage() {
  let res = useApi<UseStatus>('/api/feature-use');
  let [how, setHow] = useState<How>('use');
  // only what was changed from what is proposed
  let [picks, setPicks] = useState<Record<string, boolean>>({});
  let [busy, setBusy] = useState('');
  let st = res.data;
  if (!st) {
    return res.error ? <ErrorNote error={res.error} onRetry={res.reload} /> : <Loading label="Counting" />;
  }

  let act = async (what: string, call: () => Promise<UseStatus>, said: string) => {
    setBusy(what);
    try {
      res.setData(await call());
      ToastQueue.positive(said, {timeout: 5000});
    } catch (e) {
      ToastQueue.negative(e instanceof Error ? e.message : String(e), {timeout: 8000});
    } finally {
      setBusy('');
    }
  };
  let save = async () => {
    setBusy('save');
    try {
      let counts = await get<unknown>('/api/feature-use/export');
      await downloadText(JSON.stringify(counts, null, 1), `fusion-use-${new Date().toISOString().slice(0, 10)}.json`, 'application/json');
    } catch (e) {
      ToastQueue.negative(`The counts weren't saved: ${e instanceof Error ? e.message : String(e)}`, {timeout: 8000});
    } finally {
      setBusy('');
    }
  };

  let proposed = st.features.filter(f => f.propose).sort((a, b) => Number(b.propose === 'yes') - Number(a.propose === 'yes') || b.used - a.used);
  let picked = proposed.filter(f => picks[f.id] ?? f.propose === 'yes');
  let done = st.features.filter(f => f.works);
  let shown = HOW.find(h => h.id === how) || HOW[0];
  let rows = st.features.filter(f => f.state === how).sort((a, b) => b.lately - a.lately || b.used - a.used || b.ran - a.ran || b.opened - a.opened);

  return (
    <PlacePage title="What you use"
      lead="How often you open and use each part of Fusion, and what goes wrong. It’s counted on this computer, stays here and is never sent."
      actions={<Button variant="secondary" isPending={busy === 'save'} onPress={save}>Save the counts as a file</Button>}>

      {(!!proposed.length || !!done.length) && (
        <List title="Did these work for you?"
          note={done.length ? `${done.length} already marked` : undefined}
          empty={!proposed.length ? 'Everything you’ve used so far is marked. New ones show here as you use them.' : undefined}
          actions={!!proposed.length && (
            <Button variant="accent" isDisabled={!picked.length} isPending={busy === 'works'} onPress={() => {
              let n = picked.length;
              act('works', () => post<UseStatus>('/api/feature-use/works', {ids: picked.map(f => f.id), works: true}), `${plural(n, 'feature')} marked as working`).then(() => setPicks({}));
            }}>{picked.length === 1 ? 'This one works' : picked.length ? `These ${picked.length} work` : 'These work'}</Button>
          )}>
          {proposed.map(f => (
            <Row key={f.id} title={f.name} href={f.href || undefined} meta={told(f)}
              lead={<Checkbox aria-label={`${f.name} works`} isSelected={picks[f.id] ?? f.propose === 'yes'} onChange={v => setPicks({...picks, [f.id]: v})} />}
              end={f.propose && f.propose !== 'yes' ? <State tone="wait">{UNSURE[f.propose]}</State> : undefined} />
          ))}
        </List>
      )}

      <div role="group" aria-label="Which features" className="fu-placeacts">
        {HOW.map(h => (
          <button key={h.id} type="button" className={`fu-btn fu-sm${h.id === how ? ' fu-on' : ''}`} aria-pressed={h.id === how} onClick={() => setHow(h.id)}>
            {h.label} {st!.features.filter(f => f.state === h.id).length}
          </button>
        ))}
      </div>
      <List title={shown.label} note={shown.about} empty={!rows.length ? shown.empty : undefined}>
        {rows.map(f => (
          <Row key={f.id} title={f.name} href={f.href || undefined} meta={[f.place, told(f)].filter(Boolean).join(' · ')}
            end={f.works ? <State tone="good">Works for you</State> : f.wrong && f.state !== 'wrong' ? <State tone="wait">Sometimes fails</State> : undefined} />
        ))}
      </List>

      <List title="Counting" note={st.on && st.since ? `Since ${day(st.since)}` : 'Off'}>
        <Row title="Count what I use on this computer"
          meta={st.forced_off ? `${st.forced_off} is set on this computer, so nothing is counted.`
            : 'Names of features and how often, by day. Never what you search for, open or write. What you did before counting began is read from your archive where it left a trace.'}
          end={<Switch aria-label="Count what I use on this computer" isSelected={st.on} isDisabled={!!st.forced_off || !!busy}
            onChange={on => act('on', () => put<UseStatus>('/api/feature-use', {on}), on ? 'Counting is on' : 'Counting is off')} />} />
        <Row title="Clear the counts" meta="Starts again from nothing, and forgets what you marked as working. Your files stay as they are."
          end={(
            <DialogTrigger>
              <Button variant="secondary">Clear</Button>
              <AlertDialog variant="destructive" title="Clear the counts?" primaryActionLabel="Clear" cancelLabel="Keep them"
                onPrimaryAction={() => act('clear', () => del<UseStatus>('/api/feature-use'), 'The counts are cleared')}>
                Every count and everything you marked as working is removed from this computer. This can’t be undone.
              </AlertDialog>
            </DialogTrigger>
          )} />
      </List>
    </PlacePage>
  );
}
