// Questions about a text, a picture or a sound, answered with how sure it is, by a model that only decides (ADR-136).
import {useState} from 'react';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Slider} from '@react-spectrum/s2/Slider';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {Act} from '../place/parts';
import {Btn, Pills} from '../ui/fusion';
import {Ask, Given, Kind, PRESETS, asksFrom, bodyOf, newAsk, ready} from './asks';
import {Bar, Status, ThingBox, given, sent, useAnswer, type Thing} from './thing';

const KINDS: [Kind, string][] = [['yes', 'Yes or no'], ['choice', 'Choose one'], ['score', 'Score']];
const MODELS: [string, string][] = [['auto', 'The best for it'], ['laya', 'Laya: small and exact, texts'], ['gliner', 'GLiNER: longer texts'], ['embeddinggemma', 'EmbeddingGemma: pictures and sounds too'], ['gemma4', 'Gemma 4: the surest, slower, 3 GB']];

function OneAsk({ask, n, set, drop}: {ask: Ask; n: number; set: (a: Ask) => void; drop?: () => void}) {
  let answers = (to: Ask['answers']) => set({...ask, answers: to});
  let word = ask.kind === 'score' ? 'Step' : 'Answer';
  return (
    <li className="fu-checkask">
      <div className="fu-askhead">
        <Pills label={`Kind of question ${n + 1}`} value={ask.kind} options={KINDS} onChange={k => set({...newAsk(k as Kind, ask.name, ask.ask), id: ask.id})} />
        {drop && <Act icon="close" onPress={drop}>Remove</Act>}
      </div>
      <TextField label="Name" value={ask.name} onChange={name => set({...ask, name})} />
      <TextField label={ask.kind === 'yes' ? 'Yes means' : 'The question'} description={ask.kind === 'yes' ? 'Say it as something that is so, such as “It can’t wait until tomorrow.”' : ask.kind === 'score' ? 'The steps go from the least to the most' : undefined} value={ask.ask} onChange={a => set({...ask, ask: a})} />
      {ask.kind === 'yes' ? <Slider label="Say yes from" minValue={0.05} maxValue={0.95} step={0.05} value={ask.threshold} formatOptions={{style: 'percent'}} onChange={threshold => set({...ask, threshold})} /> : (
        <>
          <ul className="fu-askrows">
            {ask.answers.map((a, i) => (
              <li key={i}>
                <TextField label={`${word} ${i + 1}`} value={a.key} onChange={key => answers(ask.answers.map((x, j) => (j === i ? {...x, key} : x)))} />
                <TextField label="When to pick it" value={a.about} onChange={about => answers(ask.answers.map((x, j) => (j === i ? {...x, about} : x)))} />
                {ask.answers.length > 2 && <Btn label={`Remove ${word.toLowerCase()} ${i + 1}`} onPress={() => answers(ask.answers.filter((_, j) => j !== i))}>Remove</Btn>}
              </li>
            ))}
          </ul>
          <div><Btn onPress={() => answers([...ask.answers, {key: '', about: ''}])}>{ask.kind === 'score' ? 'Add a step' : 'Add an answer'}</Btn></div>
        </>
      )}
    </li>
  );
}

function Said({name, ask, a}: {name: string; ask: Ask; a: Given}) {
  let rows = ask.kind === 'yes' ? [{key: 'Yes', p: a.noul || 0, on: !!a.value}, {key: 'No', p: 1 - (a.noul || 0), on: !a.value}] : Object.entries(a.probabilities).map(([key, p]) => ({key, p, on: key === a.choice}));
  let said = ask.kind === 'yes' ? (a.value ? 'Yes' : 'No') : a.choice!.split(': ')[0];
  return (
    <li>
      <h3>{name}: <b>{said}</b></h3>
      <ul className="fu-livebars" aria-label={`How likely each answer is: ${name}`}>{rows.map(r => <Bar key={r.key} name={r.key} value={r.p} on={r.on} />)}</ul>
      {a.likely && a.likely.length > 1 && <p className="fu-makenote">Not sure: it could also be {a.likely.filter(l => l !== a.choice).map(l => l.split(': ')[0]).join(' or ')}.</p>}
      {a.score != null && <p className="fu-makenote">On average {(a.score).toFixed(1)}, counting the steps from the first.</p>}
    </li>
  );
}

export function AskTab() {
  let [preset, setPreset] = useState('message');
  let [thing, setThing] = useState<Thing>({text: PRESETS[0].text});
  let [asks, setAsks] = useState<Ask[]>(PRESETS[0].asks);
  let [model, setModel] = useState(PRESETS[0].model);
  let [json, setJson] = useState<string | null>(null);
  let [wrong, setWrong] = useState('');
  let questions = bodyOf(asks);
  let some = Object.keys(questions).length > 0;
  let {data, error, busy} = useAnswer<{answers: Record<string, Given>}>('/api/decide', some && given(thing) ? {...sent(thing), questions, model: thing.image || thing.sound ? (model === 'laya' || model === 'gliner' ? 'auto' : model) : model} : null);
  let by = data && Object.values(data.answers)[0]?.model;
  return (
    <div className="fu-checkgrid">
      <div className="fu-makeform">
        <Picker label="Start from" selectedKey={preset} onSelectionChange={k => {
          let p = PRESETS.find(x => x.id === k)!;
          setPreset(p.id);
          setAsks(p.asks());
          setModel(p.model);
          setJson(null);
          setThing(p.text ? {text: p.text} : thing.image ? thing : {text: ''});
        }}>
          {PRESETS.map(p => <PickerItem key={p.id} id={p.id}>{p.name}</PickerItem>)}
        </Picker>
        <ThingBox label={preset === 'picture' ? 'What to ask about: use a picture' : 'What to ask about'} value={thing} onChange={setThing} />
        {json == null ? (
          <>
            <ol className="fu-asks" aria-label="Questions">
              {asks.map((a, n) => <OneAsk key={a.id} ask={a} n={n} set={to => setAsks(asks.map(x => (x.id === a.id ? to : x)))} drop={asks.length > 1 ? () => setAsks(asks.filter(x => x.id !== a.id)) : undefined} />)}
            </ol>
            <div className="fu-makerow">
              <Btn onPress={() => setAsks([...asks, newAsk('yes')])}>Add a question</Btn>
              <Btn quiet onPress={() => { setWrong(''); setJson(JSON.stringify(questions, null, 2)); }}>Edit as JSON</Btn>
            </div>
          </>
        ) : (
          <>
            <TextArea label="The questions, as JSON" description="What POST /api/decide takes, and what the decision steps of a workflow show" value={json} onChange={setJson} />
            {wrong && <p className="fu-makenote" data-bad role="alert">{wrong}</p>}
            <div className="fu-makerow">
              <Btn primary onPress={() => {
                try {
                  setAsks(asksFrom(json!));
                  setJson(null);
                } catch (e: any) {
                  setWrong(e instanceof SyntaxError ? `That isn’t JSON: ${e.message}` : e.message);
                }
              }}>Use these</Btn>
              <Btn onPress={() => void navigator.clipboard.writeText(json!).then(() => ToastQueue.positive('Copied', {timeout: 2000}), e => ToastQueue.negative(e?.message || String(e)))}>Copy</Btn>
              <Btn onPress={() => setJson(null)}>Back to the form</Btn>
            </div>
          </>
        )}
        <Picker label="Model" selectedKey={model} onSelectionChange={k => setModel(String(k))}>
          {MODELS.map(([id, name]) => <PickerItem key={id} id={id}>{name}</PickerItem>)}
        </Picker>
      </div>
      <section className="fu-checkout" aria-label="Answers" aria-busy={busy}>
        <h2>Answers</h2>
        {data && (
          <ul className="fu-said">
            {Object.keys(questions).map(name => {
              let a = data!.answers[name];
              let ask = asks.filter(ready)[Object.keys(questions).indexOf(name)];
              return a && ask && (ask.kind === 'yes') === (a.type === 'noul') ? <Said key={name} name={name} ask={ask} a={a} /> : null;
            })}
          </ul>
        )}
        <Status busy={busy} error={error} first={!data}>{!given(thing) ? 'Write a text, or use a picture or a sound.' : !some ? 'Fill in a question.' : by ? `Read by ${by}, on this computer. ${thing.sound ? 'It’s rough with sounds: to hear what a sound is, use Capture › Live.' : 'A small model can be wrong: 50% means it doesn’t know.'}` : ''}</Status>
      </section>
    </div>
  );
}
