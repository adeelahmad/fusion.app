// The voice controls a chat's composer carries (ADR-131): a microphone (hold it, or Space, to talk; or
// hands-free: Fusion listens and a pause sends), what you said heard by Fusion's whisper.cpp and sent as the
// question, and the answer spoken back when the question was asked by voice. Talking over a reply, the stop
// button or Esc stops it.
import {useCallback, useEffect, useRef, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {ToggleButton} from '@react-spectrum/s2/ToggleButton';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Microphone from '@react-spectrum/s2/icons/Microphone';
import VolumeOff from '@react-spectrum/s2/icons/VolumeOff';
import {Mic, loadVoice, saveVoice, speakReply, stopSpeaking, transcribe, useSpeaking, useVoiceState, warmUp} from './voice';

type Phase = 'off' | 'ready' | 'talking' | 'hearing';

/** How long a pause ends what was said (hands-free), and the longest one turn may be. */
const PAUSE_MS = 900;
const MAX_MS = 45_000;
const START_MS = 130;

function typing(t: EventTarget | null) {
  let el = t as HTMLElement | null;
  return !!el && (el.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(el.tagName) || !!el.closest('[contenteditable="true"],[role="textbox"]'));
}

export function VoiceControls({onTranscript, busy = false, reply, disabled = false}: {
  /** What was said, as words: send it as the question. */
  onTranscript: (text: string) => void;
  /** An answer is being worked on: hands-free waits, and a new answer is spoken when it comes. */
  busy?: boolean;
  /** The latest answer: spoken when the question before it was asked by voice. */
  reply?: {id: string; text: string} | null;
  disabled?: boolean;
}) {
  let v = useVoiceState();
  let speaking = useSpeaking();
  let [phase, setPhase] = useState<Phase>('off');
  let [level, setLevel] = useState(0);
  let mic = useRef<Mic | null>(null);
  let phaseRef = useRef<Phase>('off');
  let asked = useRef(false);           // the question now being answered came by voice
  let lastReply = useRef(reply?.id);
  let idleTimer = useRef<number>(0);
  let vad = useRef({floor: 0.01, above: 0, below: 0, started: 0});
  let handsFree = v?.settings.mode === 'hands-free';
  let busyRef = useRef(busy);
  busyRef.current = busy;
  let handsRef = useRef(handsFree);
  handsRef.current = handsFree;
  let speakingRef = useRef(speaking);
  speakingRef.current = speaking;
  let sendRef = useRef(onTranscript);
  sendRef.current = onTranscript;

  useEffect(() => {
    loadVoice().catch(() => {});
  }, []);

  let go = (p: Phase) => {
    phaseRef.current = p;
    setPhase(p);
  };

  let close = useCallback(() => {
    mic.current?.close();
    mic.current = null;
    go('off');
    setLevel(0);
  }, []);

  useEffect(() => close, [close]);

  let finish = useCallback(async () => {
    let m = mic.current;
    if (!m || phaseRef.current !== 'talking') {
      return;
    }
    let {blob, seconds} = m.end();
    if (seconds < 0.35) {
      go('ready');
      return;
    }
    go('hearing');
    try {
      let heard = await transcribe(blob);
      let text = heard.text.trim();
      if (text) {
        asked.current = true;
        sendRef.current(text);
      } else if (!handsRef.current) {
        ToastQueue.info('Nothing was heard. Hold the microphone while you speak, a little closer.', {timeout: 4000});
      }
    } catch (e: any) {
      ToastQueue.negative(e?.message || 'What you said couldn’t be heard.', {timeout: 8000});
    } finally {
      if (mic.current) {
        go('ready');
      }
    }
  }, []);

  let begin = useCallback(() => {
    let m = mic.current;
    if (!m || phaseRef.current !== 'ready') {
      return;
    }
    stopSpeaking();          // talking over a reply stops it
    m.begin();
    vad.current.started = performance.now();
    go('talking');
  }, []);

  // each frame of the microphone: the meter, and in hands-free, when talk starts and ends
  let onFrame = useCallback((rms: number) => {
    setLevel(l => (Math.abs(l - rms) > 0.004 ? rms : l));
    if (!handsRef.current) {
      if (phaseRef.current === 'talking' && performance.now() - vad.current.started > MAX_MS) {
        finish();
      }
      return;
    }
    let st = vad.current;
    let frameMs = (2048 / (mic.current?.rate || 48000)) * 1000;
    let threshold = Math.max(0.012, st.floor * 3) * (speakingRef.current ? 2.5 : 1);
    let loud = rms > threshold;
    if (phaseRef.current === 'ready') {
      if (!loud) {
        st.floor = st.floor * 0.95 + rms * 0.05;
      }
      st.above = loud ? st.above + frameMs : 0;
      let need = speakingRef.current ? START_MS * 2 : START_MS;
      if (st.above >= need && !busyRef.current) {
        st.above = 0;
        st.below = 0;
        begin();
      }
    } else if (phaseRef.current === 'talking') {
      st.below = loud ? 0 : st.below + frameMs;
      if (st.below >= PAUSE_MS || performance.now() - st.started > MAX_MS) {
        st.below = 0;
        finish();
      }
    }
  }, [begin, finish]);

  // the microphone always reports to the latest handler
  useEffect(() => {
    if (mic.current) {
      mic.current.onFrame = onFrame;
    }
  }, [onFrame]);

  let open = useCallback(async () => {
    if (mic.current) {
      return true;
    }
    let m = new Mic();
    m.onFrame = onFrame;
    try {
      await m.open();
    } catch (e: any) {
      let denied = e?.name === 'NotAllowedError' || e?.name === 'SecurityError';
      ToastQueue.negative(denied
        ? 'Fusion isn’t allowed to use the microphone. Allow it for this page (or for Fusion in System Settings › Privacy & Security › Microphone), then try again.'
        : (e?.message || 'The microphone couldn’t be opened.'), {timeout: 10000});
      return false;
    }
    mic.current = m;
    vad.current = {floor: 0.01, above: 0, below: 0, started: 0};
    go('ready');
    warmUp();
    return true;
  }, [onFrame]);

  // push-to-talk leaves the microphone open a while after a turn, then lets it go
  useEffect(() => {
    window.clearTimeout(idleTimer.current);
    if (!handsFree && phase === 'ready') {
      idleTimer.current = window.setTimeout(close, 30_000);
    }
    return () => window.clearTimeout(idleTimer.current);
  }, [phase, handsFree, close]);

  // switching to push-to-talk ends hands-free listening
  useEffect(() => {
    if (!handsFree && phaseRef.current === 'ready') {
      close();
    }
  }, [handsFree, close]);

  // a new answer to a question asked by voice is spoken (Settings › Voice › Speak answers)
  useEffect(() => {
    if (!reply || reply.id === lastReply.current) {
      return;
    }
    lastReply.current = reply.id;
    if (asked.current && !busy) {
      asked.current = false;
      if (v?.settings.speak_replies !== false) {
        speakReply(reply.text);
      }
    }
  }, [reply, busy, v?.settings.speak_replies]);

  // Esc stops a reply being spoken
  useEffect(() => {
    if (!speaking) {
      return;
    }
    let onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        stopSpeaking();
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [speaking]);

  // push-to-talk: hold Space (when not typing) to talk
  let pressed = useRef(0);
  let stopOnRelease = useRef(false);
  let pressStart = useCallback(async () => {
    if (disabled || handsRef.current) {
      return;
    }
    if (phaseRef.current === 'talking') {
      stopOnRelease.current = true;
      return;
    }
    stopOnRelease.current = false;
    pressed.current = performance.now();
    if (await open()) {
      begin();
    }
  }, [disabled, open, begin]);
  let pressEnd = useCallback(() => {
    if (handsRef.current) {
      return;
    }
    // a quick click starts talking and the next click sends; holding sends when let go
    if (stopOnRelease.current || performance.now() - pressed.current > 350) {
      stopOnRelease.current = false;
      finish();
    }
  }, [finish]);

  useEffect(() => {
    if (handsFree || disabled) {
      return;
    }
    let down = (e: KeyboardEvent) => {
      if (e.code === 'Space' && !e.repeat && !e.metaKey && !e.ctrlKey && !e.altKey && !typing(e.target)) {
        e.preventDefault();
        pressStart();
      }
    };
    let up = (e: KeyboardEvent) => {
      if (e.code === 'Space' && phaseRef.current === 'talking' && !typing(e.target)) {
        e.preventDefault();
        stopOnRelease.current = true;
        pressEnd();
      }
    };
    window.addEventListener('keydown', down);
    window.addEventListener('keyup', up);
    return () => {
      window.removeEventListener('keydown', down);
      window.removeEventListener('keyup', up);
    };
  }, [handsFree, disabled, pressStart, pressEnd]);

  let toggleHandsFree = async (on: boolean) => {
    try {
      await saveVoice({mode: on ? 'hands-free' : 'push-to-talk'});
      if (on) {
        await open();
      }
    } catch (e: any) {
      ToastQueue.negative(e?.message || 'The voice mode wasn’t changed.', {timeout: 6000});
    }
  };

  let listening = phase !== 'off';
  let status = phase === 'talking' ? (handsFree ? 'Listening… pause to send' : 'Listening… let go to send')
    : phase === 'hearing' ? 'Hearing what you said…'
    : speaking ? 'Speaking: talk, press Esc or Stop to interrupt'
    : handsFree && listening ? (busy ? 'Waiting for the answer' : 'Listening for you')
    : '';
  let hearingProblem = v && !v.hearing ? v.hearing_problem : '';
  let pct = Math.min(100, Math.round(Math.sqrt(level) * 220));

  return (
    <div className={style({display: 'flex', alignItems: 'center', gap: 4, minWidth: 0})}>
      {handsFree ? (
        <ToggleButton size="S" isQuiet isSelected={listening} isDisabled={disabled || !!hearingProblem}
          onChange={on => (on ? open() : close())}
          aria-label={listening ? 'Stop listening' : 'Start listening'}>
          <Microphone /><Text>{listening ? 'Listening' : 'Listen'}</Text>
        </ToggleButton>
      ) : (
        <ActionButton size="S" isQuiet isDisabled={disabled || !!hearingProblem}
          onPressStart={() => pressStart()} onPressEnd={() => pressEnd()}
          aria-label={phase === 'talking' ? 'Send what you said' : 'Hold to talk (or hold Space)'}>
          <Microphone /><Text>{phase === 'talking' ? 'Send' : 'Talk'}</Text>
        </ActionButton>
      )}
      <ToggleButton size="S" isQuiet isSelected={handsFree} onChange={toggleHandsFree} isDisabled={disabled || !v}
        aria-label="Hands-free: Fusion listens and a pause sends">
        <Text>Hands-free</Text>
      </ToggleButton>
      {listening && (
        <span aria-hidden className={style({display: 'inline-block', width: 40, height: 4, borderRadius: 'full', backgroundColor: 'gray-200', overflow: 'hidden'})}>
          <span style={{display: 'block', height: '100%', width: `${phase === 'talking' ? Math.max(pct, 8) : pct}%`, background: 'var(--fu-accent, #3b63fb)', transition: 'width 80ms linear'}} />
        </span>
      )}
      {speaking && (
        <ActionButton size="S" isQuiet onPress={() => stopSpeaking()} aria-label="Stop speaking">
          <VolumeOff /><Text>Stop</Text>
        </ActionButton>
      )}
      <span role="status" aria-live="polite" className={style({font: 'ui-xs', color: 'neutral-subdued', whiteSpace: 'nowrap', overflow: 'hidden', textOverflow: 'ellipsis'})}
        title={hearingProblem || undefined}>
        {hearingProblem ? 'Voice needs a speech model' : status}
      </span>
    </div>
  );
}
