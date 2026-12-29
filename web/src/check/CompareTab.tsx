// How alike two things are (POST /api/compare), and how a text sounds (POST /api/tone).
import {useState} from 'react';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {Btn} from '../ui/fusion';
import {Bar, EMPTY, Status, ThingBox, given, percent, sent, useAnswer, type Thing} from './thing';

const PAIRS: [string, string, string][] = [
  ['The same, in other words', 'How do I change my password?', 'I forgot my password and need a new one.'],
  ['The same subject', 'How do I change my password?', 'My account is locked.'],
  ['Nothing in common', 'How do I change my password?', 'Bananas grow in warm places.'],
  ['Two languages', 'The train leaves at eight in the morning.', 'Le train part à huit heures du matin.']
];

export function CompareTab() {
  let [a, setA] = useState<Thing>({text: PAIRS[0][1]});
  let [b, setB] = useState<Thing>({text: PAIRS[0][2]});
  let {data, error, busy} = useAnswer<{score: number; alike: number; say: string; model: string; ms: number}>('/api/compare', given(a) && given(b) ? {a: sent(a), b: sent(b)} : null);
  return (
    <div className="fu-makeform">
      <div className="fu-makerow" role="group" aria-label="Try a pair">
        {PAIRS.map(([name, x, y]) => <Btn key={name} small onPress={() => { setA({text: x}); setB({text: y}); }}>{name}</Btn>)}
      </div>
      <div className="fu-pair">
        <ThingBox label="The first" value={a} onChange={setA} />
        <ThingBox label="The second" value={b} onChange={setB} />
      </div>
      <section className="fu-checkout" aria-label="How alike" aria-busy={busy}>
        {data && (
          <>
            <h2>{data.say}</h2>
            <ul className="fu-livebars" aria-label="How alike"><Bar name="Alike" value={data.alike} /></ul>
          </>
        )}
        <Status busy={busy} error={error} first={!data}>{data ? `Cosine similarity ${data.score.toFixed(3)}, by ${data.model} on this computer in ${data.ms} ms. A text and a picture that belong together score lower than two texts do; the bar allows for that.` : 'Give two things: texts, pictures or sounds, in any mix.'}</Status>
        {(a.image || a.sound || b.image || b.sound) && <div><Btn onPress={() => { setA(EMPTY); setB(EMPTY); }}>Start again</Btn></div>}
      </section>
    </div>
  );
}

const TONES: [string, string][] = [['mobilebert', 'MobileBERT: surer'], ['average', 'Average word: quickest'], ['words', 'A list of words: no model']];
interface Tone {label: string; positive: number; negative: number; model: string; sentences: {text: string; label: string; positive: number; negative: number}[]}
const SAYS: Record<string, string> = {positive: 'Positive', negative: 'Negative', neutral: 'Neither', mixed: 'Mixed'};

export function ToneTab() {
  let [text, setText] = useState('The room was lovely and the breakfast was the best I have had. The lift was broken all week, though, and nobody told us.');
  let [model, setModel] = useState('mobilebert');
  let {data, error, busy} = useAnswer<Tone>('/api/tone', text.trim() ? {text, model} : null);
  return (
    <div className="fu-makeform">
      <TextArea label="An English text" description="A review, a message or a comment. It says how the words read, not how the writer feels." value={text} onChange={setText} />
      <Picker label="Model" selectedKey={model} onSelectionChange={k => setModel(String(k))}>
        {TONES.map(([id, name]) => <PickerItem key={id} id={id}>{name}</PickerItem>)}
      </Picker>
      <section className="fu-checkout" aria-label="How it reads" aria-busy={busy}>
        {data && (
          <>
            <h2>{SAYS[data.label] || data.label}</h2>
            <ul className="fu-livebars" aria-label="As a whole"><Bar name="Positive" value={data.positive} /><Bar name="Negative" value={data.negative} /></ul>
            {data.sentences.length > 1 && (
              <ul className="fu-tones" aria-label="Sentence by sentence">
                {data.sentences.map((s, i) => <li key={i}><span>{s.text}</span><b data-tone={s.label}>{SAYS[s.label] || s.label} {percent(Math.max(s.positive, s.negative))}</b></li>)}
              </ul>
            )}
          </>
        )}
        <Status busy={busy} error={error} first={!data}>{data ? `Read by ${data.model}, on this computer.` : 'Write or paste a text.'}</Status>
      </section>
    </div>
  );
}
