// What was done to a recording before it was transcribed, as small marks with a tooltip each: the repairs (hum,
// clipping, clicks, noise, missing treble, a voice picked out of music), a transcript taken from a copy, parts
// heard before in other recordings; on the recording's page, the usual clean-up too (hiss filtered, silences cut,
// the level evened out).
import {Focusable} from 'react-aria';
import {TooltipTrigger, Tooltip} from '@react-spectrum/s2/Tooltip';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {clock, plural} from '../format';

export interface Measured {
  snr_db?: number;
  hum_hz?: number;
  hum_db?: number;
  clipped_ratio?: number;
  clicks_per_min?: number;
  bandwidth_hz?: number;
}
/** POST /api/files/prep's answer for one recording. */
export interface Prep {
  restore: string[];
  measured: Measured;
  reused_from: number | null;
  reused_from_name: string | null;
  reused_parts: number;
  reused_s: number;
  /** only some voices' parts were transcribed (known voices only, or a collection's voice rule) */
  voices?: KnownOnly | null;
}
export interface KnownOnly {
  /** the voice rules that decided it */
  rules: string[];
  /** whose parts were kept */
  kept: string[];
  /** lines from the others, left out */
  lines_left_out: number;
}
export interface Speech {
  noise_floor_db?: number;
  silence_threshold_db?: number | null;
  kept_s?: number;
  media_s?: number;
  /** how loud the speech was (dB), how far quiet voices were lifted, how pauses were cut */
  speech_db?: number | null;
  lift?: 'normal' | 'strong' | 'whisper' | 'off';
  silence?: 'normal' | 'gentle' | 'off';
  light_filter?: boolean;
}
interface Mark {
  key: string;
  emoji: string;
  label: string;
  tip: string;
}

function db(v: number | undefined): string {
  return v == null ? '' : `${Math.round(v)} dB`;
}

function step(raw: string, m: Measured): Mark {
  let [name, ...rest] = raw.split(':');
  let arg = rest.join(':').trim();
  let snr = m.snr_db != null ? ` Speech was ${db(m.snr_db)} above the noise.` : '';
  switch (name.trim().toLowerCase()) {
    case 'dehum':
      return {key: raw, emoji: '🔌', label: 'Hum removed', tip: `Mains hum${m.hum_hz ? ` at ${Math.round(m.hum_hz)} Hz` : ''}${m.hum_db ? ` (${db(m.hum_db)} above the sound around it)` : ''} was notched out, with its harmonics.`};
    case 'declip':
      return {key: raw, emoji: '🩹', label: 'Clipping repaired', tip: `${m.clipped_ratio != null ? `${(m.clipped_ratio * 100).toFixed(2)}% of the sound was` : 'Some of the sound was'} too loud for the recorder (clipped); the flattened peaks were rebuilt.`};
    case 'declick':
      return {key: raw, emoji: '✨', label: 'Clicks removed', tip: `${m.clicks_per_min != null ? `About ${Math.round(m.clicks_per_min)} clicks a minute were` : 'Clicks and crackle were'} taken out.`};
    case 'gtcrn':
      return {key: raw, emoji: '🎧', label: 'Noise reduced', tip: `Background noise was reduced with GTCRN (a speech enhancement model).${snr}`};
    case 'isolate':
      return {key: raw, emoji: '🗣️', label: 'Voice isolated', tip: `The voice was separated from the background with the voice isolation model${arg ? ` (${arg})` : ''}.${snr}`};
    case 'lavasr':
      return {key: raw, emoji: '📶', label: 'Treble restored', tip: `${m.bandwidth_hz ? `The sound only reached ${(m.bandwidth_hz / 1000).toFixed(1)} kHz` : 'The high frequencies were missing'} (a phone line, a low bitrate); they were rebuilt with LavaSR.`};
    case 'vocals':
      return {key: raw, emoji: '🎤', label: 'Voices taken from music', tip: 'The voices were separated from the music (Demucs) before transcribing.'};
    case 'audiosep':
      return {key: raw, emoji: '🎯', label: 'Sound picked out', tip: `${arg ? `“${arg}”` : 'What was asked for'} was separated from everything else (AudioSep).`};
  }
  return {key: raw, emoji: '🔧', label: name, tip: `Repaired with ${raw} before transcribing.`};
}

/** The marks for a recording; `speech` (the clean-up's numbers) adds the usual clean-up, `reuse` the reuse marks. */
export function prepMarks(p: Prep | null | undefined, speech?: Speech | null, reuse = true): Mark[] {
  let out: Mark[] = [];
  for (let s of p?.restore || []) {
    out.push(step(s, p?.measured || {}));
  }
  if (p && reuse && p.reused_from != null) {
    out.push({key: 'reused', emoji: '♻️', label: 'Transcript from a copy', tip: `The same recording as ${p.reused_from_name || `#${p.reused_from}`}: its transcript was taken, nothing was transcribed again.`});
  }
  if (p && reuse && p.reused_parts > 0) {
    out.push({key: 'parts', emoji: '🧩', label: 'Parts heard before', tip: `${plural(p.reused_parts, 'part')} (${clock(p.reused_s)} in all) had been heard before in other recordings: their lines were taken from there.`});
  }
  if (speech && speech.kept_s != null) {
    let cut = speech.media_s ? Math.max(0, speech.media_s - speech.kept_s) : 0;
    let done = [speech.light_filter === false ? '' : 'Hiss filtered', speech.lift === 'off' ? '' : 'the level evened out',
      speech.silence === 'off' ? 'no pauses cut' : speech.silence === 'gentle' ? 'only long pauses cut' : 'the silences cut'].filter(Boolean);
    out.push({key: 'cleaned', emoji: '✂️', label: 'Cleaned up', tip: `${done.join(', ').replace(/^./, c => c.toUpperCase())}: ${clock(speech.kept_s)} of speech kept${speech.media_s ? ` of ${clock(speech.media_s)} (${clock(cut)} of silence)` : ''}${speech.silence_threshold_db != null ? `; quieter than ${db(speech.silence_threshold_db)} counted as silence` : ''}.`});
    if (speech.lift === 'strong' || speech.lift === 'whisper') {
      let gap = speech.speech_db != null && speech.noise_floor_db != null ? ` The speech was only ${db(speech.speech_db - speech.noise_floor_db)} above the room's noise.` : '';
      out.push({key: 'lift', emoji: speech.lift === 'whisper' ? '🤫' : '🔊', label: speech.lift === 'whisper' ? 'Whispers lifted' : 'Quiet voices lifted',
        tip: `Quiet voices were made louder before transcribing (${speech.lift === 'whisper' ? 'up to +30 dB' : 'up to +24 dB'}), so far and quiet speech came through.${gap}`});
    }
  }
  return out;
}

const mark = style({
  display: 'inline-flex',
  alignItems: 'center',
  gap: 4,
  font: 'ui-xs',
  lineHeight: 'ui',
  paddingX: 4,
  borderRadius: 'sm',
  backgroundColor: 'gray-100',
  cursor: 'default'
});

/** The marks, each with its tooltip (and the label beside the emoji when `labels`). */
export function PrepMarks({marks, labels = false}: {marks: Mark[]; labels?: boolean}) {
  if (!marks.length) {
    return null;
  }
  return (
    <span className={style({display: 'inline-flex', gap: 4, flexWrap: 'wrap', alignItems: 'center'})} aria-label="Before transcribing">
      {marks.map(m => (
        <TooltipTrigger key={m.key} delay={250}>
          <Focusable>
            <span role="img" tabIndex={0} aria-label={`${m.label}: ${m.tip}`} className={mark}>
              <span aria-hidden>{m.emoji}</span>
              {labels && <span aria-hidden>{m.label}</span>}
            </span>
          </Focusable>
          <Tooltip><strong>{m.label}</strong>. {m.tip}</Tooltip>
        </TooltipTrigger>
      ))}
    </span>
  );
}

/** An amber badge on a transcript that holds only some voices' parts (known voices only, or a voice rule), with
 * whose parts were kept and how many lines were left out; Transcribe the rest fills it in (ADR-133). */
export function KnownOnlyBadge({voices}: {voices: KnownOnly | null | undefined}) {
  if (!voices) {
    return null;
  }
  let k = voices.kept;
  let who = !k.length ? 'the voices you know' : k.length === 1 ? k[0] : `${k.slice(0, -1).join(', ')} and ${k[k.length - 1]}`;
  let left = voices.lines_left_out ? `${plural(voices.lines_left_out, 'line')} from others left out` : 'the others left out';
  let tip = `Only the parts of ${who} were transcribed; ${left}${voices.rules.length ? ` (${voices.rules.join('; ')})` : ''}. Transcribe the rest fills in the parts left out, keeping these lines and your corrections.`;
  return (
    <TooltipTrigger delay={250}>
      <Focusable>
        <span role="img" tabIndex={0} aria-label={`Transcribed in part: ${tip}`} className={knownOnly}>Transcribed in part</span>
      </Focusable>
      <Tooltip>{tip}</Tooltip>
    </TooltipTrigger>
  );
}

const knownOnly = style({
  display: 'inline-flex', alignItems: 'center', paddingX: 8, height: 20, borderRadius: 'full', font: 'ui-xs',
  fontWeight: 'bold', backgroundColor: 'yellow-200', color: 'yellow-1100', whiteSpace: 'nowrap', cursor: 'default'
});
