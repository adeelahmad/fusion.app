// AI asked about the words picked in a note (POST /api/write): put right, shorter, longer, plainer, in another language,
// or whatever you say. What it writes is shown first; it goes in the note, over your words or under them, when you
// press. The first three are done by small models on this computer, the rest by the model picked in Settings › AI.
import {useEffect, useRef, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {keep, kept} from '../kept';
import type {Asking} from './asks';
import {failed} from './model';
import {ByModel, NotInNote, useWriting, WrittenOut} from './WriteWith';

/** What's asked, by its job's name in the API; `under`: what it writes goes after your words, not in their place. */
const ASKS: [string, string, 'under'?][] = [
  ['proofread', 'Put it right'], ['shorter', 'Shorter'], ['longer', 'Longer'], ['plain', 'Plainer words'],
  ['short', 'Summary', 'under'], ['points', 'Key points', 'under'], ['todos', 'To-dos in it', 'under'], ['explain', 'Explain it', 'under'], ['more', 'Go on writing', 'under']
];
const LANGUAGES = ['English', 'Arabic', 'Chinese', 'Dutch', 'French', 'German', 'Greek', 'Hindi', 'Indonesian', 'Italian', 'Japanese', 'Korean', 'Persian', 'Polish', 'Portuguese', 'Punjabi', 'Russian', 'Spanish', 'Turkish', 'Ukrainian', 'Urdu', 'Vietnamese'];

interface Ask {job: string; name: string; under?: boolean; more?: {language?: string; ask?: string}}

export function AskWords({asking}: {asking: Asking}) {
  let [ask, setAsk] = useState<Ask | null>(asking.start ? {job: asking.start, name: ASKS.find(a => a[0] === asking.start)?.[1] || '', under: true} : null);
  return ask ? <Answer key={JSON.stringify(ask)} asking={asking} ask={ask} back={asking.start ? undefined : () => setAsk(null)} /> : <Choose text={asking.text} pick={setAsk} />;
}

function Choose({text, pick}: {text: string; pick: (a: Ask) => void}) {
  let [said, setSaid] = useState('');
  let [language, setLanguage] = useState(() => kept('notes.translate') || 'English');
  let box = useRef<HTMLInputElement>(null);
  useEffect(() => box.current?.focus(), []);
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">Ask AI</Heading>
          <Content>
            <blockquote className="fu-askwords">{text.length > 240 ? `${text.slice(0, 240)}…` : text}</blockquote>
            <form className="fu-askown" onSubmit={e => {
              e.preventDefault();
              said.trim() && pick({job: 'ask', name: said.trim(), more: {ask: said.trim()}});
            }}>
              <input ref={box} className="fu-input" aria-label="What should be done with it?" placeholder="Say what you want: make it a table, sound friendlier" maxLength={1000} value={said} onChange={e => setSaid(e.target.value)} />
              <button type="submit" className="fu-btn" disabled={!said.trim()}>Ask</button>
            </form>
            <div className="fu-askpicks">{ASKS.map(([job, name, under]) => <button key={job} type="button" className="fu-btn" onClick={() => pick({job, name, under: !!under})}>{name}</button>)}</div>
            <div className="fu-askown">
              <select className="fu-input" aria-label="Language" value={language} onChange={e => setLanguage(e.target.value)}>{LANGUAGES.map(l => <option key={l}>{l}</option>)}</select>
              <button type="button" className="fu-btn" onClick={() => {
                keep('notes.translate', language);
                pick({job: 'translate', name: `In ${language}`, more: {language}});
              }}>Translate</button>
            </div>
          </Content>
          <ButtonGroup><Button variant="secondary" onPress={close}>Cancel</Button></ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

function Answer({asking, ask, back}: {asking: Asking; ask: Ask; back?: () => void}) {
  let w = useWriting({job: ask.job, text: asking.text, ...ask.more});
  let put = async (how: 'over' | 'under', close: () => void) => {
    try {
      if (await (how === 'over' ? asking.over! : asking.under)(w.out.marked || w.out.text)) {
        close();
      } else {
        ToastQueue.negative('Those words changed meanwhile. Copy this and paste it where you want it.', {timeout: 6000});
      }
    } catch (e) {
      failed(e);
    }
  };
  let ready = w.out.done && !!w.out.text.trim();
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">{ask.name}</Heading>
          <Content>
            <WrittenOut w={w} />
            <NotInNote w={w} />
            <ByModel w={w} proof={ask.job === 'proofread'} found={ask.job === 'todos'} />
          </Content>
          <ButtonGroup>
            {back ? <Button variant="secondary" onPress={back}>Back</Button> : <Button variant="secondary" onPress={close}>Close</Button>}
            {w.error || w.out.done ? <Button variant="secondary" onPress={w.again}>Try again</Button> : null}
            {ready ? <Button variant="secondary" onPress={() => void navigator.clipboard.writeText(w.out.text).then(() => ToastQueue.positive('Copied', {timeout: 2000}), failed)}>Copy</Button> : null}
            {ready ? <Button variant={ask.under || !asking.over ? 'accent' : 'secondary'} onPress={() => void put('under', close)}>Put it under</Button> : null}
            {ready && asking.over ? <Button variant={ask.under ? 'secondary' : 'accent'} onPress={() => void put('over', close)}>Replace</Button> : null}
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
