// Learning at night (ADR-184): Fusion looks at what's new when nobody is using this computer, makes examples, teaches
// the models it's worth it for, and says here in the morning what it learned or why it didn't. Off until it's turned
// on. `Night` is the Learning page's part; `NightLine` is Home's one line the morning after.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Switch} from '@react-spectrum/s2/Switch';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post, put, useApi} from '../api';
import {dateTime, plural} from '../format';
import {runInBackground} from '../jobs';
import {navigate} from '../router';
import {Section} from './Page';

type Settings = {
  on: boolean; from: string; to: string; away: number; switch: 'auto' | 'ask'; writer: 'here' | 'connected'; budget: number;
};
type Did = {kind: string; title: string; state: string; text: string; run: number | null};
type Kept = {
  id: number; state: 'going' | 'done' | 'stopped'; started: number; ended: number | null; note: string; headline: string;
  wrote: {files: number; questions: number; note: string}; models: Did[];
};
type Connected = {
  provider: string; model: string; agreed: boolean; here: boolean;
  terms: {says: 'own' | 'allowed' | 'limits' | 'unknown'; text: string; link: string; read: string};
};
export type NightView = {settings: Settings; doing: string | null; next: string; connected: Connected | null; nights: Kept[]};

/** Better first, then what waits, then the rest; what had nothing to learn is one line. */
const FIRST = ['switched', 'waiting', 'training', 'failed', 'kept', 'stopped', 'needs_setup', 'needs_corrections'];

function wrote(k: Kept) {
  let w = k.wrote;
  if (!w.questions && !w.note) return null;
  return `${w.questions ? `Wrote ${plural(w.questions, 'question')} about ${plural(w.files, 'file')} to learn from` : 'Wrote no questions'}${w.note ? ` (${w.note})` : ''}.`;
}

function NightReport({night, open}: {night: Kept; open?: boolean}) {
  let told = night.models.filter(m => FIRST.includes(m.state)).sort((a, b) => FIRST.indexOf(a.state) - FIRST.indexOf(b.state));
  let nothing = night.models.filter(m => !FIRST.includes(m.state));
  let questions = wrote(night);
  return (
    <details open={open}>
      <summary><b>{night.headline}</b> <span className="fu-muted">{dateTime(night.started)}</span></summary>
      <ul style={{marginBlock: 8}}>
        {night.state === 'stopped' && night.note && <li>Stopped early: {night.note}.</li>}
        {questions && <li>{questions}</li>}
        {told.map(m => <li key={m.kind}><b>{m.title}:</b> {m.text}</li>)}
        {nothing.map(m => <li key={m.kind} className="fu-muted">{m.title}: {m.text}</li>)}
      </ul>
    </details>
  );
}

export function Night({night, reload}: {night: NightView; reload: () => void}) {
  let [busy, setBusy] = useState(false);
  let s = night.settings;
  let set = async (change: Partial<Settings> & {agree?: boolean}) => {
    setBusy(true);
    try {
      await put('/api/learning/night', change);
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 10000});
    } finally {
      setBusy(false);
      reload();
    }
  };
  let time = (key: 'from' | 'to', label: string) => (
    <TextField key={s[key]} label={label} type="time" defaultValue={s[key]} isDisabled={busy}
      onBlur={e => {
        let v = (e.target as HTMLInputElement).value;
        if (v && v !== s[key]) set({[key]: v});
      }} />
  );
  let [last, ...before] = night.nights;
  return (
    <Section title="Learn at night" label="Learn at night"
      description="When nobody is using this computer, Fusion looks at what's new, writes examples from it, and teaches the models it's worth it for. A model is used only if it does better on examples it never saw, and one press goes back. Everything runs on your own computers."
      actions={
        <Button variant="secondary" isDisabled={night.doing !== null}
          onPress={async () => {
            await runInBackground({title: "Learning from what's new", request: () => post('/api/learning/night/run'), onEnd: reload});
            reload();
          }}>
          <Text>Learn now</Text>
        </Button>
      }>
      <Switch isSelected={s.on} isDisabled={busy} onChange={on => set({on})}>Learn by itself at night</Switch>
      <p className="fu-muted" role="status" style={{marginBlock: 8}}>{night.next === 'Off' ? 'Off. Until you turn it on, each model below learns when enough corrections are in.' : `${night.next}.`}</p>
      {last && <NightReport night={last} open />}
      {before.length > 0 && (
        <details>
          <summary>Nights before</summary>
          <div style={{marginInlineStart: 16}}>{before.map(k => <NightReport key={k.id} night={k} />)}</div>
        </details>
      )}
      <details>
        <summary>When, and who writes the examples</summary>
        <div style={{display: 'flex', gap: 16, flexWrap: 'wrap', alignItems: 'end', marginBlock: 12}}>
          {time('from', 'From')}
          {time('to', 'Until')}
          <NumberField label="After nobody used it for (minutes)" minValue={5} maxValue={480} value={s.away} isDisabled={busy}
            onChange={v => Number.isFinite(v) && v !== s.away && set({away: v})} />
          <Picker label="When a model does better" selectedKey={s.switch} isDisabled={busy}
            onSelectionChange={k => k && k !== s.switch && set({switch: k as 'auto' | 'ask'})}>
            <PickerItem id="auto">Use it at once</PickerItem>
            <PickerItem id="ask">Wait for my OK</PickerItem>
          </Picker>
        </div>
        <p className="fu-muted">It waits while someone or something else uses the computer, on battery, when it's hot, while a backup runs, and with less than 5 GB free. If the computer was asleep, it learns the next time nobody has used it for an hour. The first night downloads the models that write the questions.</p>
        <Writer night={night} busy={busy} set={set} />
      </details>
    </Section>
  );
}

const SAYS = {
  own: 'It runs on your own computers.', allowed: 'Its terms allow this.', limits: 'Its terms limit this.', unknown: 'What its terms say about this isn\'t known.'
};

/** Who writes the examples: the models here, or the connected AI after a yes to that one, up to a monthly limit. */
function Writer({night, busy, set}: {night: NightView; busy: boolean; set: (c: any) => void}) {
  let s = night.settings;
  let c = night.connected;
  let [choosing, setChoosing] = useState(false);
  let [agree, setAgree] = useState(false);
  let connected = s.writer === 'connected';
  let ask = choosing || (connected && c !== null && !c.here && !c.agreed);
  return (
    <>
      <Picker label="Who writes the examples" selectedKey={connected || choosing ? 'connected' : 'here'} isDisabled={busy}
        onSelectionChange={k => {
          if (k === 'here') {
            setChoosing(false);
            if (connected) set({writer: 'here', agree: false});
          } else if (!connected) {
            if (c?.here) set({writer: 'connected'}); else setChoosing(true);
          }
        }}>
        <PickerItem id="here">Models on this computer (free)</PickerItem>
        <PickerItem id="connected">{c ? `Your connected AI (${c.model || c.provider})` : 'Your connected AI'}</PickerItem>
      </Picker>
      {ask && !c && <p>No AI is connected. <a href="/settings?section=ai" onClick={e => { e.preventDefault(); navigate('/settings?section=ai'); }}>Set one up in Settings</a> first.</p>}
      {ask && c && (
        <div className="fu-well" style={{marginBlock: 12}}>
          <p><b>{c.provider} would be sent passages of your files</b>, up to 40 files a night, to write questions about them. Hidden numbers are left out. It costs what {c.provider} charges, up to the limit below.</p>
          <p>{SAYS[c.terms.says]} {c.terms.text} {c.terms.link && <a href={c.terms.link} target="_blank" rel="noreferrer">Read the terms</a>} <span className="fu-muted">(read on {c.terms.read}; terms change)</span></p>
          <Checkbox isSelected={agree} onChange={setAgree}>Send passages of my files to {c.provider}</Checkbox>
          <div style={{marginBlockStart: 12}}>
            <Button variant="accent" isDisabled={!agree || busy} onPress={() => { set({writer: 'connected', agree: true}); setChoosing(false); setAgree(false); }}>
              <Text>Use {c.provider}</Text>
            </Button>
          </div>
        </div>
      )}
      {(connected || choosing) && !c?.here && (
        <NumberField label="At most, a month (USD)" minValue={0} maxValue={1000} step={0.5} value={s.budget} isDisabled={busy}
          onChange={v => Number.isFinite(v) && v !== s.budget && set({budget: v})} />
      )}
    </>
  );
}

/** Home: what the last night came to, for a day, when something changed or waits. */
export function NightLine() {
  let {data} = useApi<NightView>('/api/learning/night');
  let k = data?.nights[0];
  if (!k?.ended || Date.now() / 1000 - k.ended > 86400) return null;
  if (!k.models.some(m => m.state === 'switched' || m.state === 'waiting')) return null;
  return <a className="fu-homewaiting" href="/learning" onClick={e => { e.preventDefault(); navigate('/learning'); }}>Learned overnight: {k.headline}</a>;
}
