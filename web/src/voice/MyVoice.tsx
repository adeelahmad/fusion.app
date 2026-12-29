// Settings › Languages and speech › My voice (ADR-181): a copy of the owner's own voice for Fusion to read in. They say yes aloud with
// four words picked this time, then read a passage in the language Fusion will read to them; it's kept on the computer
// Fusion runs on, and deleted with one press.
import {useCallback, useEffect, useRef, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {ApiError, del, get} from '../api';
import {Mic, microphoneOff} from './voice';

interface Passage {id: string; name: string; rtl: boolean; text: string}
interface Mine {have: boolean; made?: string | null; language?: string | null; yes: string; passages: Passage[]}

const column = style({display: 'flex', flexDirection: 'column', gap: 12, alignItems: 'start'});
const quote = style({font: 'body-lg', padding: 16, borderRadius: 'lg', backgroundColor: 'layer-1', width: 'full', boxSizing: 'border-box'});
const problemText = style({font: 'body-sm', color: 'negative'});

/** The longest a reading may take: the microphone closes by itself then. */
const LONGEST_MS = 90_000;

async function sendWav(path: string, wav: Blob): Promise<any> {
  let res = await fetch(path, {method: 'POST', headers: {'X-Fusion': '1', 'X-Pytts': '1', 'Content-Type': 'audio/wav'}, body: wav, credentials: 'same-origin'});
  let data = await res.json().catch(() => null);
  if (!res.ok) {
    throw new ApiError(data?.error || res.statusText, res.status, data);
  }
  return data;
}

export function MyVoice({onChange}: {onChange: (have: boolean) => void}) {
  let [mine, setMine] = useState<Mine | null>(null);
  let [step, setStep] = useState<'' | 'yes' | 'passage'>('');
  let [state, setState] = useState<'' | 'reading' | 'working'>('');
  let [language, setLanguage] = useState('ur');
  let [problem, setProblem] = useState('');
  let [note, setNote] = useState('');
  let mic = useRef<Mic | null>(null);
  let timer = useRef(0);
  let audio = useRef<HTMLAudioElement | null>(null);

  let load = useCallback(() => get<Mine>('/api/voice/mine').then(m => {
    setMine(m);
    return m;
  }), []);

  let closeMic = () => {
    window.clearTimeout(timer.current);
    mic.current?.close();
    mic.current = null;
  };

  useEffect(() => {
    load().catch(() => {});
    return () => {
      closeMic();
      audio.current?.pause();
    };
  }, [load]);

  if (!mine) {
    return null;
  }
  let passage = mine.passages.find(p => p.id === language) || mine.passages[0];

  let begin = async () => {
    setProblem('');
    setNote('');
    try {
      await load();
      setStep('yes');
    } catch (e: any) {
      setProblem(e?.message || 'Fusion couldn’t be reached.');
    }
  };

  let stop = () => {
    closeMic();
    setState('');
    setStep('');
    setProblem('');
  };

  let read = async () => {
    setProblem('');
    microphoneOff();
    let m = new Mic();
    try {
      await m.open();
    } catch (e: any) {
      m.close();
      setProblem(e?.name === 'NotAllowedError' ? 'The microphone is blocked. Allow it for this page in the browser’s site settings, then try again.' : e?.message || 'The microphone couldn’t be opened.');
      return;
    }
    mic.current = m;
    m.begin();
    setState('reading');
    timer.current = window.setTimeout(done, LONGEST_MS);
  };

  let done = async () => {
    let m = mic.current;
    if (!m) {
      return;
    }
    let {blob} = m.end();
    closeMic();
    setState('working');
    try {
      if (step === 'yes') {
        await sendWav('/api/voice/mine/agree', blob);
        setStep('passage');
      } else {
        await sendWav(`/api/voice/mine?language=${passage.id}`, blob);
        setStep('');
        setNote('Fusion has your voice. Pick My voice in Make and in Read aloud. For voice chat, set Voices from to Fusion’s own voices first.');
        await load();
        onChange(true);
      }
    } catch (e: any) {
      setProblem(e?.message || 'That didn’t work. Try again.');
      if (e?.status === 410) {
        await load().catch(() => {});
        setStep('yes');
      }
    } finally {
      setState('');
    }
  };

  let listen = async () => {
    setProblem('');
    setState('working');
    try {
      let text = (mine.passages.find(p => p.id === mine.language) || passage).text.split(/(?<=[.۔।])\s/).slice(0, 2).join(' ');
      let res = await fetch('/api/voice/speak', {
        method: 'POST',
        headers: {'X-Fusion': '1', 'X-Pytts': '1', 'Content-Type': 'application/json'},
        body: JSON.stringify({text, voice: 'mine', engine: 'kokoro', rate: 1, markdown: false}),
        credentials: 'same-origin'
      });
      if (!res.ok) {
        throw new Error((await res.json().catch(() => null))?.error || res.statusText);
      }
      let url = URL.createObjectURL(await res.blob());
      audio.current?.pause();
      audio.current = new Audio(url);
      audio.current.onended = () => URL.revokeObjectURL(url);
      await audio.current.play();
    } catch (e: any) {
      setProblem(e?.message || 'That couldn’t be played.');
    } finally {
      setState('');
    }
  };

  let forget = async () => {
    setProblem('');
    try {
      await del('/api/voice/mine');
      setNote('Your voice is deleted. Recordings made in it stay until you delete them.');
      await load();
      onChange(false);
    } catch (e: any) {
      setProblem(e?.message || 'Your voice couldn’t be deleted.');
    }
  };

  let recorder = (label: string) => (
    <ButtonGroup>
      {state === 'reading'
        ? <Button variant="accent" onPress={done}>Done</Button>
        : <Button variant="accent" isPending={state === 'working'} onPress={read}>{label}</Button>}
      <Button variant="secondary" isDisabled={state === 'working'} onPress={stop}>Cancel</Button>
    </ButtonGroup>
  );

  return (
    <div className={column} id="my-voice">
      <h3 className="fu-h3">My voice</h3>
      <span className="fu-muted">Fusion can read aloud in a copy of your own voice, in Urdu, Punjabi, Hindi and English. Only yours: you say yes aloud first, and Fusion checks that the same person reads the rest. The copy stays on the computer Fusion runs on; the recordings aren’t kept. Every file made with it says it was made by AI.</span>
      {!step && mine.have && (
        <>
          <span>{`Recorded ${mine.made ? new Date(mine.made).toLocaleDateString() : 'before'}, reading ${mine.passages.find(p => p.id === mine.language)?.name || 'aloud'}.`}</span>
          <ButtonGroup>
            <Button variant="secondary" isPending={state === 'working'} onPress={listen}>Listen</Button>
            <Button variant="secondary" onPress={begin}>Record it again</Button>
            <Button variant="negative" onPress={forget}>Delete my voice</Button>
          </ButtonGroup>
        </>
      )}
      {!step && !mine.have && <Button variant="secondary" onPress={begin}>Record my voice</Button>}
      {step === 'yes' && (
        <>
          <span><b>Step 1 of 2.</b> Read this aloud. It’s your yes, and today’s words show it’s you, now.</span>
          <div className={quote} lang="en">{mine.yes}</div>
          {recorder('Start reading')}
        </>
      )}
      {step === 'passage' && (
        <>
          <span><b>Step 2 of 2.</b> Pick the language Fusion will read to you most, and read this aloud as you normally speak. A voice recorded only in English reads Urdu and Punjabi badly.</span>
          <Picker label="Language" selectedKey={passage.id} isDisabled={state !== ''} onSelectionChange={k => setLanguage(String(k))}>
            {mine.passages.map(p => <PickerItem key={p.id} id={p.id}>{p.name}</PickerItem>)}
          </Picker>
          <div className={quote} lang={passage.id === 'pnb' ? 'pa-Arab' : passage.id} dir={passage.rtl ? 'rtl' : 'ltr'}>{passage.text}</div>
          {recorder('Start reading')}
        </>
      )}
      <span role="status" className="fu-muted">{state === 'reading' ? 'Listening. Press Done when you’ve read it all.' : state === 'working' && step ? 'Checking what you read…' : note}</span>
      {problem && <span role="alert" className={problemText}>{problem}</span>}
    </div>
  );
}
