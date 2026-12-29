// Voice chat (ADR-131, ADR-155): the microphone, what's said sent to Fusion as it's said and heard there (by Apple's
// on-device recognition or Fusion's own model), and answers read as they're written, by the system's voices through
// Fusion (macOS), Fusion's own, or the browser's. Shared by Ask and the assistant dock: mount <VoiceControls> by the
// composer and <VoiceLive> above it.
import {useSyncExternalStore} from 'react';
import {get, put, ApiError} from '../api';

export type VoiceMode = 'push-to-talk' | 'hands-free';

export interface VoiceSettings {
  voice: string;
  rate: number;
  mode: VoiceMode;
  speak_replies: boolean;
  language: string;
  engine: 'fusion' | 'browser' | 'kokoro';
  /** Who hears: Apple's on-device recognition for the languages it knows, or always Fusion's own model. */
  hearing: 'auto' | 'fusion';
}

export interface VoiceState {
  settings: VoiceSettings;
  system_voice: boolean;
  hearing: boolean;
  hearing_problem: string;
  hearing_model: string;
  /** The languages Apple hears on the computer Fusion runs on, and those whose model is there already. */
  apple?: string[];
  apple_here?: string[];
}

export interface SystemVoice {
  id: string;
  name: string;
  language: string;
  quality: 'default' | 'enhanced' | 'premium';
}

export const DEFAULT_SETTINGS: VoiceSettings = {voice: '', rate: 1, mode: 'push-to-talk', speak_replies: true, language: '', engine: 'fusion', hearing: 'auto'};

// ---- settings, shared by every voice control on the page ----

let state: VoiceState | null = null;
let loading: Promise<VoiceState> | null = null;
const listeners = new Set<() => void>();
const changed = () => listeners.forEach(l => l());

export function loadVoice(force = false): Promise<VoiceState> {
  if (state && !force) {
    return Promise.resolve(state);
  }
  if (!loading || force) {
    loading = get<VoiceState>('/api/voice').then(v => {
      state = v;
      changed();
      return v;
    }).finally(() => {
      loading = null;
    });
  }
  return loading;
}

export async function saveVoice(change: Partial<VoiceSettings>): Promise<VoiceState> {
  state = await put<VoiceState>('/api/voice/settings', change);
  changed();
  return state;
}

export function useVoiceState(): VoiceState | null {
  return useSyncExternalStore(subscribe, () => state);
}

function subscribe(l: () => void) {
  listeners.add(l);
  return () => listeners.delete(l);
}

// ---- speaking ----

type Speaking = {on: boolean};
let speaking: Speaking = {on: false};
const speakListeners = new Set<() => void>();
const setSpeaking = (on: boolean) => {
  if (speaking.on !== on) {
    speaking = {on};
    speakListeners.forEach(l => l());
  }
};

/** Whether a reply is being spoken now. */
export function useSpeaking(): boolean {
  return useSyncExternalStore(l => {
    speakListeners.add(l);
    return () => speakListeners.delete(l);
  }, () => speaking.on);
}

let turn = 0;           // each reply a new turn: stopping ends every chunk of the one before
let audio: HTMLAudioElement | null = null;
let audioUrl = '';
let volume = 1;

/** Turn what's being said down (someone may be talking over it) or back up. False: this voice can't be turned down. */
export function duck(on: boolean): boolean {
  volume = on ? 0.25 : 1;
  if (audio) {
    audio.volume = volume;
  }
  return !!audio;
}

/** An answer in sentences of up to ~300 characters, so the first is heard while the rest are made. */
export function chunks(text: string): string[] {
  let sentences = text.replace(/\s+/g, ' ').trim().match(/[^.!?。！？۔।]+[.!?。！？۔।]*["”’)]*\s*/g) || [];
  let out: string[] = [];
  let cur = '';
  for (let s of sentences) {
    if (cur && (cur.length + s.length > 300 || out.length === 0 && cur.length > 80)) {
      out.push(cur.trim());
      cur = '';
    }
    cur += s;
  }
  if (cur.trim()) {
    out.push(cur.trim());
  }
  return out;
}

/** Markdown to what's worth saying (the server does the same; this one is for the browser's voices). */
export function speakableText(md: string): string {
  return md
    .replace(/```[\s\S]*?```/g, ' ')
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/\[([^\]]+)\]\([^)]*\)/g, '$1')
    .replace(/\[(#|x\d)[^\]]*\]/g, '')
    .replace(/\[[\d,\s-]+\]/g, '')
    .replace(/https?:\/\/\S+/g, '')
    .replace(/^[ \t]*(#{1,6}|>|[-*+]|\d{1,3}[.)])[ \t]+/gm, '')
    .replace(/[*_`~|]+/g, ' ')
    .replace(/\s+/g, ' ')
    .trim();
}

/** Stop whatever is being said (a reply, a test). */
export function stopSpeaking() {
  turn++;
  if (audio) {
    audio.pause();
    audio.src = '';
    audio = null;
  }
  if (audioUrl) {
    URL.revokeObjectURL(audioUrl);
    audioUrl = '';
  }
  volume = 1;
  if (typeof speechSynthesis !== 'undefined') {
    speechSynthesis.cancel();
  }
  setSpeaking(false);
}

async function fusionAudio(text: string, s: VoiceSettings, signal?: AbortSignal): Promise<Blob> {
  let res = await fetch('/api/voice/speak', {
    method: 'POST',
    headers: {'X-Fusion': '1', 'X-Pytts': '1', 'Content-Type': 'application/json'},
    body: JSON.stringify({text, voice: s.voice, engine: s.engine, rate: s.rate, markdown: false}),
    credentials: 'same-origin',
    signal
  });
  if (!res.ok) {
    let data = await res.json().catch(() => null);
    throw new ApiError(data?.error || res.statusText, res.status, data);
  }
  return res.blob();
}

function playBlob(blob: Blob, mine: number): Promise<void> {
  return new Promise((resolve, reject) => {
    if (mine !== turn) {
      resolve();
      return;
    }
    audioUrl = URL.createObjectURL(blob);
    let a = new Audio(audioUrl);
    a.volume = volume;
    audio = a;
    a.onended = () => resolve();
    a.onpause = () => mine !== turn && resolve();
    a.onerror = () => reject(new Error('The reply couldn’t be played.'));
    a.play().catch(reject);
  });
}

function browserSay(text: string, s: VoiceSettings, mine: number): Promise<void> {
  return new Promise(resolve => {
    if (typeof speechSynthesis === 'undefined' || mine !== turn) {
      resolve();
      return;
    }
    let u = new SpeechSynthesisUtterance(text);
    let v = speechSynthesis.getVoices().find(x => x.voiceURI === s.voice || x.name === s.voice);
    if (v) {
      u.voice = v;
    }
    u.rate = s.rate;
    u.onend = () => resolve();
    u.onerror = () => resolve();
    speechSynthesis.speak(u);
  });
}

/** The part of an answer still being written that won't change: up to its last finished sentence or line. */
export function finishedPart(md: string): string {
  // (a code block that hasn't closed isn't read, so what's in it can't end a sentence)
  let open = md.split('```').length % 2 === 0 ? md.lastIndexOf('```') : -1;
  let t = open >= 0 ? md.slice(0, open) : md;
  let end = 0;
  for (let m of t.matchAll(/[.!?]["”’)\]*_]*(?=\s)|[。！？۔।]|\n/g)) {
    let at = m.index + m[0].length;
    let before = t.slice(Math.max(0, m.index - 6), m.index);
    // "Dr. " and "3. " end nothing
    if (m[0][0] === '.' && /(^|[\s(])(\d{1,3}|[A-Z]|Mr|Mrs|Ms|Dr|St|vs|e\.g|i\.e|etc)$/.test(before)) {
      continue;
    }
    end = at;
  }
  // a link cut in half reads as brackets
  let part = t.slice(0, end);
  let half = part.lastIndexOf('[');
  return half >= 0 && !part.slice(half).includes(']') ? part.slice(0, half) : part;
}

/** Reads one answer aloud, from its first sentence while the rest is still being written. */
export class Reader {
  private mine: number;
  private said = '';                 // what was handed over so far, as spoken words
  private queue: string[] = [];
  private over = false;
  private wake: () => void = () => {};
  readonly done: Promise<void>;

  constructor() {
    stopSpeaking();
    this.mine = ++turn;
    this.done = this.run();
  }

  get stopped() {
    return this.mine !== turn;
  }

  /** The answer so far (Markdown): its new finished sentences are read. */
  write(soFar: string) {
    this.take(speakableText(finishedPart(soFar)));
  }

  /** The whole answer: whatever of it wasn't read yet is. */
  end(whole: string) {
    this.take(speakableText(whole));
    this.over = true;
    this.wake();
  }

  private take(words: string) {
    let rest = '';
    if (this.said.startsWith(words)) {
      return;                          // started over, and not past what was read
    }
    if (words.startsWith(this.said)) {
      rest = words.slice(this.said.length);
    } else if (words.length > 0) {
      // it was written again another way: go on after the last sentence of it that was read, else from the start
      let last = this.said.match(/[^.!?。！？۔।]+[.!?。！？۔।]*\s*$/)?.[0].trim() || '';
      let at = last.length > 12 ? words.lastIndexOf(last) : -1;
      rest = at >= 0 ? words.slice(at + last.length) : words;
    }
    if (!rest.trim()) {
      return;
    }
    this.said = words;
    this.queue.push(...chunks(rest));
    this.wake();
  }

  private async next(): Promise<string | null> {
    while (!this.queue.length && !this.over && !this.stopped) {
      await new Promise<void>(r => {
        this.wake = r;
        window.setTimeout(r, 500);     // (stopping doesn't wake it)
      });
    }
    return this.stopped ? null : this.queue.shift() ?? null;
  }

  private async run() {
    let v = state || await loadVoice().catch(() => null);
    let s = v?.settings || DEFAULT_SETTINGS;
    let viaFusion = s.engine === 'kokoro' || (s.engine === 'fusion' && !!v?.system_voice);
    let make = (p: string | null) => {
      let b = p !== null && viaFusion ? fusionAudio(p, s) : null;
      b?.catch(() => {});
      return b;
    };
    try {
      let part = await this.next();
      let blob = make(part);
      while (part !== null && !this.stopped) {
        setSpeaking(true);
        // the next part is made while this one plays, if it's written by then
        let after: string | null = null;
        let afterBlob: Promise<Blob> | null = null;
        if (blob) {
          let got: Blob;
          try {
            got = await blob;
          } catch (e: any) {
            if (e?.status === 422 || e?.status === 409) {
              // no voice here reads this language, or it's still downloading: the words are on the screen
              problem(e.message);
              return;
            }
            viaFusion = false;         // Fusion can't speak here after all: the browser says the rest
            await browserSay(part, s, this.mine);
            part = await this.next();
            blob = null;
            continue;
          }
          let playing = playBlob(got, this.mine);
          if (this.queue.length) {
            after = this.queue.shift()!;
            afterBlob = make(after);
          }
          await playing;
        } else {
          await browserSay(part, s, this.mine);
        }
        if (after === null && !this.stopped) {
          after = await this.next();
          afterBlob = make(after);
        }
        part = after;
        blob = afterBlob;
      }
    } finally {
      if (!this.stopped) {
        setSpeaking(false);
      }
    }
  }
}

let problem: (why: string) => void = () => {};
/** Where to say that an answer can't be read aloud. */
export function onSpeechProblem(f: (why: string) => void) {
  problem = f;
}

/** Say a whole text aloud. Anything already being said stops first. Resolves when it's done or stopped. */
export async function speakReply(markdown: string): Promise<void> {
  let r = new Reader();
  r.end(markdown);
  await r.done;
}

/** A short spoken yes or no; null: neither. A longer sentence with a yes in it isn't one. */
export function yesOrNo(said: string): boolean | null {
  let words: string[] = said.normalize('NFC').toLowerCase().replace(/[’']/g, '').match(/[\p{L}\p{M}]+/gu) || [];
  if (!words.length || words.length > 5) {
    return null;
  }
  let has = (list: string[]) => list.some(w => words.includes(w.normalize('NFC')));
  let not = has(['dont', 'not', 'never']);
  let stop = has(['cancel', 'stop']);
  let no = has(['no', 'nope', 'nahi', 'nahin', 'نہیں', 'نہ', 'ਨਹੀਂ', 'ਨਾ', 'नहीं', 'ना', 'nein', 'non']);
  let yes = has(['yes', 'yeah', 'yep', 'yup', 'sure', 'ok', 'okay', 'allow', 'haan', 'han', 'ہاں', 'جی', 'ਹਾਂ', 'ਜੀ', 'हाँ', 'हां', 'जी', 'ja', 'oui', 'si', 'sí']);
  if (not || stop) {
    // "don't allow it" and "stop" are no; "don't stop" could be either
    return not && stop ? null : has(['yes', 'yeah', 'yep', 'yup']) ? null : false;
  }
  return no === yes ? null : yes;
}

// ---- hearing ----

/** 16 kHz mono 16-bit WAV from float samples at `rate`. */
export function wav16k(samples: Float32Array, rate: number): Blob {
  let ratio = rate / 16000;
  let n = Math.max(0, Math.floor(samples.length / ratio));
  let out = new DataView(new ArrayBuffer(44 + n * 2));
  let str = (o: number, t: string) => [...t].forEach((c, i) => out.setUint8(o + i, c.charCodeAt(0)));
  str(0, 'RIFF');
  out.setUint32(4, 36 + n * 2, true);
  str(8, 'WAVEfmt ');
  out.setUint32(16, 16, true);
  out.setUint16(20, 1, true);
  out.setUint16(22, 1, true);
  out.setUint32(24, 16000, true);
  out.setUint32(28, 32000, true);
  out.setUint16(32, 2, true);
  out.setUint16(34, 16, true);
  str(36, 'data');
  out.setUint32(40, n * 2, true);
  for (let i = 0; i < n; i++) {
    // the average of the samples this one stands for (a simple low-pass before dropping the rate)
    let a = Math.floor(i * ratio);
    let b = Math.max(a + 1, Math.floor((i + 1) * ratio));
    let sum = 0;
    for (let j = a; j < b && j < samples.length; j++) {
      sum += samples[j];
    }
    let v = Math.max(-1, Math.min(1, sum / (b - a)));
    out.setInt16(44 + i * 2, Math.round(v * 32767), true);
  }
  return new Blob([out.buffer], {type: 'audio/wav'});
}

function joined(parts: Float32Array[]): Float32Array {
  let all = new Float32Array(parts.reduce((a, c) => a + c.length, 0));
  let at = 0;
  for (let c of parts) {
    all.set(c, at);
    at += c.length;
  }
  return all;
}

// ---- what the microphone is doing, for every place that shows it ----

export interface Live {
  /** The microphone is open. */
  on: boolean;
  phase: 'off' | 'ready' | 'talking' | 'hearing';
  /** What's being said, so far. */
  words: string;
  by: '' | 'apple' | 'fusion';
}

const SILENT: Live = {on: false, phase: 'off', words: '', by: ''};
let live: Live = SILENT;
const liveListeners = new Set<() => void>();

let closeMic: (() => void) | null = null;
/** Turn the open microphone off, from wherever it's shown. */
export function microphoneOff() {
  closeMic?.();
}
export function onMicrophoneOff(f: (() => void) | null) {
  closeMic = f;
}

export function setLive(change: Partial<Live> | null) {
  let next = change ? {...live, ...change} : SILENT;
  if ((Object.keys(next) as (keyof Live)[]).some(k => next[k] !== live[k])) {
    live = next;
    liveListeners.forEach(l => l());
  }
}

export function useLive(): Live {
  return useSyncExternalStore(l => {
    liveListeners.add(l);
    return () => liveListeners.delete(l);
  }, () => live);
}

/** One thing being said, sent as it's said. `onWords` has the words so far. */
export class Saying {
  private id = Math.random().toString(36).slice(2) + Date.now().toString(36);
  private timer = 0;
  private sending: Promise<void> = Promise.resolve();
  private busy = false;
  private begun = false;
  private broken = false;
  private over = false;

  constructor(private mic: Mic, private onWords: (text: string, by: 'apple' | 'fusion') => void) {
    this.timer = window.setInterval(() => {
      if (!this.busy && !this.broken) {
        let piece = mic.take();
        if (piece) {
          this.sending = this.send(piece);
        }
      }
    }, 250);
  }

  private async post(piece: Blob | null, more: string): Promise<any> {
    let first = this.begun ? '&next=1' : `&system=${encodeURIComponent(navigator.language)}`;
    this.begun = true;
    let res = await fetch(`/api/voice/hear?id=${this.id}${first}${more}`, {
      method: 'POST',
      headers: {'X-Fusion': '1', 'X-Pytts': '1', 'Content-Type': 'audio/wav'},
      body: piece || '',
      credentials: 'same-origin'
    });
    let data = await res.json().catch(() => null);
    if (!res.ok) {
      throw new ApiError(data?.error || res.statusText, res.status, data);
    }
    return data;
  }

  private async send(piece: Blob) {
    this.busy = true;
    try {
      let got = await this.post(piece, '');
      if (!this.over) {
        this.onWords(got.text, got.by);
      }
    } catch {
      this.broken = true;              // the whole recording is sent at the end instead
    } finally {
      this.busy = false;
    }
  }

  /** It was nothing (a cough, an answer heard through the microphone): forget it. */
  drop() {
    this.over = true;
    window.clearInterval(this.timer);
    if (this.begun) {
      this.sending.then(() => this.post(null, '&drop=1')).catch(() => {});
    }
  }

  /** Everything that was said. */
  async finish(): Promise<string> {
    this.over = true;
    window.clearInterval(this.timer);
    let rest = this.mic.take(true);
    let {blob, seconds} = this.mic.end();
    if (seconds < 0.35) {
      this.drop();
      return '';
    }
    await this.sending;
    if (!this.broken) {
      try {
        return String((await this.post(rest, '&last=1')).text).trim();
      } catch (e: any) {
        // Fusion restarted or the line broke: all of it once more. Anything else is a reason to show
        if (e instanceof ApiError && e.status !== 410) {
          throw e;
        }
      }
    }
    return (await transcribe(blob)).text.trim();
  }
}

export interface Heard {
  text: string;
  language: string;
  seconds: number;
  ms: number;
}

/** What was said, a whole recording at once. */
export async function transcribe(blob: Blob, language = ''): Promise<Heard> {
  let res = await fetch(`/api/voice/transcribe${language ? `?language=${encodeURIComponent(language)}` : ''}`, {
    method: 'POST',
    headers: {'X-Fusion': '1', 'X-Pytts': '1', 'Content-Type': 'audio/wav'},
    body: blob,
    credentials: 'same-origin'
  });
  let data = await res.json().catch(() => null);
  if (!res.ok) {
    throw new ApiError(data?.error || res.statusText, res.status, data);
  }
  return data as Heard;
}

let warmed = false;
/** Load the speech model ahead of the first thing said (once a page). */
export function warmUp() {
  if (!warmed) {
    warmed = true;
    fetch('/api/voice/warm', {method: 'POST', headers: {'X-Fusion': '1', 'X-Pytts': '1'}, credentials: 'same-origin'}).catch(() => {
      warmed = false;
    });
  }
}

/**
 * The microphone, open while voice is on: its level on every frame, and the samples kept while `collect` is
 * true (plus the 300 ms before, so the first word isn't clipped).
 */
export class Mic {
  ctx: AudioContext | null = null;
  stream: MediaStream | null = null;
  node: ScriptProcessorNode | null = null;
  rate = 48000;
  collect = false;
  chunks: Float32Array[] = [];
  pre: Float32Array[] = [];
  onFrame: (rms: number) => void = () => {};
  /** How much from before begin() is kept, so the first word isn't cut (ms). */
  keep = 300;

  async open() {
    if (this.ctx) {
      return;
    }
    if (!navigator.mediaDevices?.getUserMedia) {
      throw new Error('This browser can’t use a microphone here. Open Fusion at localhost or over HTTPS.');
    }
    this.stream = await navigator.mediaDevices.getUserMedia({audio: {echoCancellation: true, noiseSuppression: true, autoGainControl: true, channelCount: 1}});
    let Ctx = window.AudioContext || (window as any).webkitAudioContext;
    this.ctx = new Ctx();
    this.rate = this.ctx.sampleRate;
    let src = this.ctx.createMediaStreamSource(this.stream);
    this.node = this.ctx.createScriptProcessor(2048, 1, 1);
    this.node.onaudioprocess = e => {
      let x = new Float32Array(e.inputBuffer.getChannelData(0));
      let sum = 0;
      for (let i = 0; i < x.length; i++) {
        sum += x[i] * x[i];
      }
      if (this.collect) {
        this.chunks.push(x);
      } else {
        this.pre.push(x);
        while (this.pre.length > Math.ceil((this.keep / 1000 * this.rate) / 2048)) {
          this.pre.shift();
        }
      }
      this.onFrame(Math.sqrt(sum / x.length));
    };
    src.connect(this.node);
    // a ScriptProcessor only runs when it goes somewhere: a silent gain
    let mute = this.ctx.createGain();
    mute.gain.value = 0;
    this.node.connect(mute);
    mute.connect(this.ctx.destination);
  }

  begin() {
    this.chunks = [...this.pre];
    this.pre = [];
    this.sent = 0;
    this.collect = true;
  }

  private sent = 0;

  /** What was kept since the last take(), as 16 kHz WAV: null when it's too little to send. */
  take(all = false): Blob | null {
    let parts = this.chunks.slice(this.sent);
    // (whole thirds, so three samples at 48 kHz make one at 16 kHz with none left over)
    let count = all ? parts.length : parts.length - (parts.length % 3);
    if (!count) {
      return null;
    }
    this.sent += count;
    return wav16k(joined(parts.slice(0, count)), this.rate);
  }

  /** What was kept since begin(), as 16 kHz WAV, and its length in seconds. */
  end(): {blob: Blob; seconds: number} {
    this.collect = false;
    let all = joined(this.chunks);
    this.chunks = [];
    return {blob: wav16k(all, this.rate), seconds: all.length / this.rate};
  }

  close() {
    this.collect = false;
    this.node?.disconnect();
    this.stream?.getTracks().forEach(t => t.stop());
    this.ctx?.close().catch(() => {});
    this.ctx = null;
    this.stream = null;
    this.node = null;
    this.chunks = [];
    this.pre = [];
  }
}
