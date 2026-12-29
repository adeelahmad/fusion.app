// Any text, heard at once in a voice made on this computer: the first sentence plays while the next ones are made.
// Press a sentence to hear it from there, go back or on by one, change the speed or the voice while it plays, stop at
// once, or keep all of it as a sound file.
import {useCallback, useEffect, useMemo, useRef, useState} from 'react';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {get, post} from '../api';
import {language} from '../format';
import {dropKeys, holdKeys, keysPlaying} from '../mediakeys';
import {Act} from '../place/parts';
import {stopSpeaking} from '../voice/voice';
import {Sentences, SPEEDS} from './Sentences';
import {said, voicesFor, type Said, type Voice} from './words';

/** The sounds made so far, so going back is at once. */
const made = new Map<string, Promise<string>>();
function sound(text: string, voice: string): Promise<string> {
  let k = `${voice}\n${text}`;
  let s = made.get(k);
  if (!s) {
    s = fetch('/api/voice/speak', {
      method: 'POST', credentials: 'same-origin', headers: {'X-Fusion': '1', 'Content-Type': 'application/json'},
      body: JSON.stringify({text, voice, rate: 1, engine: 'kokoro', markdown: false})
    }).then(async r => {
      if (!r.ok) {
        throw new Error((await r.json().catch(() => null))?.error || 'That couldn’t be read aloud.');
      }
      return URL.createObjectURL(await r.blob());
    });
    s.catch(() => made.delete(k));
    made.set(k, s);
    if (made.size > 80) {
      let [old, url] = made.entries().next().value!;
      made.delete(old);
      url.then(u => setTimeout(() => URL.revokeObjectURL(u), 60_000), () => {});
    }
  }
  return s;
}

/** Plays sentences one after another. `now`: the one being said; `state`: whether it's being made, said or paused. */
function useReader(all: Said[], voiceOf: (s: Said) => string, speed: number, title: string) {
  let [now, setNow] = useState(-1);
  let [state, setState] = useState<'off' | 'making' | 'playing' | 'paused'>('off');
  let audio = useRef<HTMLAudioElement | null>(null);
  let turn = useRef(0);
  let ref = useRef({all, voiceOf, speed});
  ref.current = {all, voiceOf, speed};
  let stop = useCallback(() => {
    turn.current++;
    audio.current?.pause();
    dropKeys(turn);
    setNow(-1);
    setState('off');
  }, []);
  let play = useCallback(async (from: number) => {
    let mine = ++turn.current;
    stopSpeaking();
    let a = audio.current ??= new Audio();
    a.pause();
    try {
      for (let i = from; i < ref.current.all.length; i++) {
        let {all: l, voiceOf: v} = ref.current;
        setNow(i);
        setState('making');
        let first = sound(l[i].text, v(l[i]));
        // (two ahead: made one after another by the same model, so no more than that waits)
        first.then(() => l.slice(i + 1, i + 3).reduce((p, s) => p.then(() => mine === turn.current ? sound(s.text, v(s)) : ''), Promise.resolve('')).catch(() => {}), () => {});
        let url = await first;
        if (mine !== turn.current) {
          return;
        }
        a.src = url;
        a.playbackRate = ref.current.speed;
        await new Promise<void>((ok, no) => {
          a.onended = () => ok();
          a.onerror = () => no(new Error('This browser couldn’t play it.'));
          a.play().then(() => mine === turn.current && setState('playing'), no);
        });
        if (mine !== turn.current) {
          return;
        }
      }
      stop();
    } catch (e: any) {
      if (mine === turn.current) {
        stop();
        ToastQueue.negative(e.message, {timeout: 8000});
      }
    }
  }, [stop]);
  useEffect(() => {
    if (audio.current) {
      audio.current.playbackRate = speed;
    }
  }, [speed]);
  useEffect(() => stop, [stop]);
  let pause = () => {
    audio.current?.pause();
    setState('paused');
  };
  let resume = () => {
    audio.current?.play().then(() => setState('playing'), () => {});
  };
  // the media keys: Next and Previous go by a sentence
  let on = useRef({play, stop, pause, resume, now, state});
  on.current = {play, stop, pause, resume, now, state};
  useEffect(() => {
    if (state === 'making' || state === 'playing') {
      holdKeys(turn, {title}, {
        play: () => on.current.resume(),
        // (nothing said yet: there's nothing to go on from)
        pause: () => (on.current.state === 'making' ? on.current.stop() : on.current.pause()),
        stop: () => on.current.stop(),
        next: () => on.current.now < ref.current.all.length - 1 && on.current.play(on.current.now + 1),
        previous: () => on.current.play(Math.max(0, on.current.now - 1))
      });
    } else if (state === 'paused') {
      keysPlaying(turn, false);
    }
  }, [state, title]);
  return {now, state, play, stop, pause, resume};
}

/** The workflow that keeps a text as a sound file. */
const READER = 'make-speech';

export function Listener({text, title, lang, auto, voices: given, first}: {
  text: string; title?: string;
  /** The text's language, when it's known (BCP-47). */
  lang?: string | null;
  /** Start as soon as it's there. */
  auto?: boolean;
  /** The voices to pick from; left out, they're asked for. */
  voices?: Voice[];
  /** Whose voice each is read in to begin with, in the order they speak; '' for one that fits. */
  first?: string[];
}) {
  let [got, setGot] = useState<Voice[] | null>(given || null);
  useEffect(() => {
    if (!given) {
      get<Voice[]>('/api/voice/voices?from=kokoro').then(setGot, () => setGot([]));
    }
  }, [given]);
  let voices = useMemo(() => given || got || [], [given, got]);
  let all = useMemo(() => said(text), [text]);
  let names = useMemo(() => [...new Set(all.map(s => s.who || ''))], [all]);
  let wanted = (first || []).join(' ');
  let fits = useMemo(() => {
    let some = voicesFor(text, voices, Math.max(1, names.length), lang);
    return some.map((v, i) => (first?.[i] && voices.some(x => x.id === first![i]) ? first![i] : v));
  }, [text, voices, names.length, lang, wanted]);
  let [own, setOwn] = useState<Record<string, string>>({});
  let [speed, setSpeed] = useState('1');
  let voiceOf = (s: Said) => own[s.who || ''] || fits[Math.max(0, names.indexOf(s.who || ''))];
  let p = useReader(all, voiceOf, Number(speed), title || 'Read aloud');
  let started = useRef(false);
  useEffect(() => {
    if (auto && !started.current && all.length && (given || got)) {
      started.current = true;
      p.play(0);
    }
  });
  let keep = async () => {
    try {
      let hosts = names.filter(Boolean).map(n => ({name: n, voice: own[n] || fits[names.indexOf(n)]}));
      await post(`/api/flows/${READER}/runs`, {scope: {by: 'none'}, input: {
        text, title: title || '', pace: Number(speed), ...(hosts.length > 1 ? {hosts} : {voice: own[names[0]] || fits[0]})}});
      ToastQueue.positive('Being made. It will be in Make, under Made by you.', {timeout: 6000});
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  if (!all.length) {
    return <p className="fu-makenote">There are no words here to read aloud.</p>;
  }
  let on = p.state !== 'off';
  return (
    <div className="fu-listen">
      <div className="fu-listenbar" role="group" aria-label="Listen">
        {p.state === 'playing' ? <Act main onPress={p.pause}>Pause</Act>
          : p.state === 'paused' ? <Act main icon="play" onPress={p.resume}>Go on</Act>
            : <Act main icon="play" disabled={p.state === 'making'} onPress={() => p.play(0)}>{p.state === 'making' ? 'Getting ready' : 'Listen'}</Act>}
        <Act disabled={!on} onPress={p.stop}>Stop</Act>
        <Act disabled={p.now < 1} onPress={() => p.play(p.now - 1)}>Back a sentence</Act>
        <Act disabled={!on || p.now >= all.length - 1} onPress={() => p.play(p.now + 1)}>Next sentence</Act>
        <Picker label="Speed" size="S" value={speed} onChange={k => setSpeed(String(k))}>
          {SPEEDS.map(s => <PickerItem key={s} id={String(s)}>{`${s}×`}</PickerItem>)}
        </Picker>
        {names.map((n, i) => (
          <Picker key={n} size="S" label={n ? `${n}’s voice` : 'Voice'} value={own[n] || fits[i]} onChange={k => setOwn(o => ({...o, [n]: String(k)}))}>
            {voices.map(v => <PickerItem key={v.id} id={v.id} textValue={v.name}>{v.language === 'mul' ? v.name : `${v.name}, ${language(v.language)}`}</PickerItem>)}
          </Picker>
        ))}
        <Act onPress={keep}>Keep as a sound file</Act>
      </div>
      <Sentences all={all} now={p.now} onPress={i => p.play(i)} label="The text. Press a sentence to hear it from there." />
    </div>
  );
}
