// What's done to a recording's sound before it's transcribed: a preset (quiet voices, whispers, a noisy room, as
// recorded...) or each option yourself. A watched folder keeps it as its default; Reprocess › Transcribe again
// takes it for one run. Empty: the settings' own.
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {Switch} from '@react-spectrum/s2/Switch';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};

export interface Prep {
  preset?: string;
  prepare?: boolean;
  denoise?: 'light' | 'off';
  enhance?: string;
  denoiser?: 'gtcrn' | 'isolate';
  level?: 'auto' | 'normal' | 'strong' | 'whisper' | 'off';
  silence?: 'auto' | 'normal' | 'gentle' | 'off';
  vad?: boolean;
  vad_threshold?: number;
}

/** The presets: [id, name, what it does, its values] (as pytts/prep.py's). */
export const PRESETS: [string, string, string, Prep][] = [
  ['standard', 'Standard', 'Noise filtered lightly, quiet voices lifted when they need it, pauses cut',
    {prepare: true, denoise: 'light', enhance: 'off', level: 'auto', silence: 'auto', vad: true, vad_threshold: 0.5}],
  ['quiet', 'Quiet voices', 'Noise reduced (GTCRN), quiet and far voices lifted strongly, only long pauses cut',
    {enhance: 'gtcrn', level: 'strong', silence: 'gentle', vad_threshold: 0.4}],
  ['whispers', 'Whispers', 'Noise reduced, quiet voices lifted as far as it goes, only long pauses cut, speech found more readily',
    {enhance: 'gtcrn', level: 'whisper', silence: 'gentle', vad_threshold: 0.3}],
  ['noisy', 'Noisy room', 'Repairs as the recording needs them: hum, clicks, clipping, noise',
    {enhance: 'auto', level: 'normal'}],
  ['as_recorded', 'As recorded', 'Nothing done to the sound: no filter, no lift, no pauses cut',
    {prepare: false, enhance: 'off'}]
];

const REPAIRS: [string, string][] = [
  ['off', 'None'], ['auto', 'As the recording needs (measured)'], ['gtcrn', 'Reduce noise (GTCRN, fast)'],
  ['dehum,declick,gtcrn', 'Hum, clicks and noise'], ['isolate', 'Isolate the voices (wants a GPU)'],
  ['vocals', 'Voices out of music']
];

/** The values a set of options comes to (a preset's, with yours over them). */
export function prepValues(p: Prep | null | undefined): Prep {
  let base = PRESETS.find(x => x[0] === p?.preset)?.[3] || {};
  let out: Prep = {...base};
  for (let [k, v] of Object.entries(p || {})) {
    if (k !== 'preset' && v !== undefined && v !== null && v !== '') {
      (out as any)[k] = v;
    }
  }
  return out;
}

/** "Whispers", "Custom: strong lift, gentle cut"... for a folder's card. */
export function prepSummary(p: Prep | null | undefined): string {
  if (!p || !Object.keys(p).length) {
    return '';
  }
  let named = PRESETS.find(x => x[0] === p.preset);
  if (named && Object.keys(p).length === 1) {
    return named[1];
  }
  let v = prepValues(p);
  let parts = [
    v.prepare === false && 'as recorded',
    v.enhance && v.enhance !== 'off' && (REPAIRS.find(r => r[0] === v.enhance)?.[1] || v.enhance).toLowerCase(),
    v.level && v.level !== 'auto' && `${v.level} lift`,
    v.silence && v.silence !== 'auto' && `${v.silence} cut`,
    v.vad === false ? 'no speech finder' : v.vad_threshold != null && v.vad_threshold < 0.5 && 'sensitive speech finder'
  ].filter(Boolean);
  return (named ? named[1] + ': ' : '') + (parts.join(', ') || 'custom');
}

export function PrepOptions({value, onChange, inheritLabel = 'As in Settings', isDisabled}: {
  value: Prep | null | undefined;
  onChange: (p: Prep | null) => void;
  /** what no options means here */
  inheritLabel?: string;
  isDisabled?: boolean;
}) {
  let p = value || {};
  let mode = !Object.keys(p).length ? 'inherit' : p.preset && Object.keys(p).length === 1 ? p.preset : 'custom';
  let v = prepValues(p);
  let set = (patch: Partial<Prep>) => {
    let next: Prep = {...prepValues(p), ...patch, preset: 'custom'};
    onChange(next);
  };
  let about = mode === 'inherit' ? 'What Settings › Languages and speech › Audio clean-up says (for every recording)'
    : mode === 'custom' ? 'Each one as you set it below' : PRESETS.find(x => x[0] === mode)?.[2];
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <Picker label="Before transcribing" value={mode} isDisabled={isDisabled} description={about}
        onChange={k => {
          let id = String(k);
          onChange(id === 'inherit' ? null : id === 'custom' ? {...prepValues(p), preset: 'custom'} : {preset: id});
        }}>
        <PickerItem id="inherit">{inheritLabel}</PickerItem>
        {PRESETS.map(([id, name]) => <PickerItem key={id} id={id}>{name}</PickerItem>)}
        <PickerItem id="custom">Custom</PickerItem>
      </Picker>
      {mode === 'custom' && (
        <div className="fu-prepcustom">
          <Switch isSelected={v.prepare !== false} isDisabled={isDisabled} onChange={on => set({prepare: on})}>
            Prepare the sound (filter, lift, cut pauses)
          </Switch>
          <Picker label="Repairs" value={v.enhance || 'off'} isDisabled={isDisabled} onChange={k => set({enhance: String(k)})}>
            {REPAIRS.map(([id, name]) => <PickerItem key={id} id={id}>{name}</PickerItem>)}
          </Picker>
          {v.prepare !== false && <>
            <Switch isSelected={v.denoise !== 'off'} isDisabled={isDisabled} onChange={on => set({denoise: on ? 'light' : 'off'})}>
              Light noise filter
            </Switch>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
              <span className={style({font: 'ui-sm', color: 'neutral-subdued'})}>Lift quiet voices</span>
              <SegmentedControl aria-label="Lift quiet voices" selectedKey={v.level || 'auto'} isDisabled={isDisabled}
                onSelectionChange={k => set({level: String(k) as Prep['level']})}>
                <SegmentedControlItem id="auto">Auto</SegmentedControlItem>
                <SegmentedControlItem id="normal">Normal</SegmentedControlItem>
                <SegmentedControlItem id="strong">Strong</SegmentedControlItem>
                <SegmentedControlItem id="whisper">Whisper</SegmentedControlItem>
                <SegmentedControlItem id="off">Off</SegmentedControlItem>
              </SegmentedControl>
            </div>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
              <span className={style({font: 'ui-sm', color: 'neutral-subdued'})}>Cut pauses</span>
              <SegmentedControl aria-label="Cut pauses" selectedKey={v.silence || 'auto'} isDisabled={isDisabled}
                onSelectionChange={k => set({silence: String(k) as Prep['silence']})}>
                <SegmentedControlItem id="auto">Auto</SegmentedControlItem>
                <SegmentedControlItem id="normal">Normal</SegmentedControlItem>
                <SegmentedControlItem id="gentle">Gentle</SegmentedControlItem>
                <SegmentedControlItem id="off">Off</SegmentedControlItem>
              </SegmentedControl>
            </div>
          </>}
          <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
            <span className={style({font: 'ui-sm', color: 'neutral-subdued'})}>Find speech</span>
            <SegmentedControl aria-label="Find speech" isDisabled={isDisabled}
              selectedKey={v.vad === false ? 'off' : (v.vad_threshold ?? 0.5) < 0.45 ? 'sensitive' : 'normal'}
              onSelectionChange={k => set(k === 'off' ? {vad: false} : {vad: true, vad_threshold: k === 'sensitive' ? 0.3 : 0.5})}>
              <SegmentedControlItem id="normal">Normal</SegmentedControlItem>
              <SegmentedControlItem id="sensitive">Sensitive</SegmentedControlItem>
              <SegmentedControlItem id="off">Off</SegmentedControlItem>
            </SegmentedControl>
          </div>
        </div>
      )}
    </div>
  );
}
