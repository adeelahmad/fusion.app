// "Without some of its words" (ADR-192): the transcript as a list to pick lines from. The ones picked are left out of
// the copy, or are all that stays; long silences can be shortened. The copy is made by the `cut-by-words` workflow.
import {useMemo, useState} from 'react';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {ListView, ListViewItem} from '@react-spectrum/s2/ListView';
import type {Selection} from '@react-spectrum/s2/ListView';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Text} from '@react-spectrum/s2/Text';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import type {Segment} from '../../api';
import {clock, plural} from '../../format';

const muted = style({font: 'body-sm', color: 'neutral-subdued', margin: 0});

export interface CutChoice {picked: number[]; keep: 'others' | 'these'; shorten: boolean; quiet: number}
export const NO_CUT: CutChoice = {picked: [], keep: 'others', shorten: false, quiet: 1};

/** What the workflow is told (rust/steps/src/cut.rs). */
export function cutParams(c: CutChoice, lines: Segment[]) {
  let on = new Set(c.picked);
  return {cut: {lines: lines.filter(l => on.has(l.idx)).map(l => [l.t0, l.t1]), keep: c.keep, quiet_s: c.shorten ? c.quiet : 0}};
}

export function nothingCut(c: CutChoice) {
  return c.keep === 'these' ? !c.picked.length : !c.picked.length && !c.shorten;
}

export function CutLines({lines, value, onChange}: {lines: Segment[]; value: CutChoice; onChange: (c: CutChoice) => void}) {
  let [find, setFind] = useState('');
  let shown = useMemo(() => {
    let f = find.trim().toLowerCase();
    return f ? lines.filter(l => l.text.toLowerCase().includes(f) || (l.speaker || '').toLowerCase().includes(f)) : lines;
  }, [lines, find]);
  let on = useMemo(() => new Set(value.picked), [value.picked]);
  if (!lines.length) {
    return <p className={muted}>There are no words to cut by yet. Transcribe the recording first.</p>;
  }
  // (lines picked before a search stay picked while it's on)
  let pick = (s: Selection) => {
    let here = new Set(shown.map(l => l.idx));
    let now = s === 'all' ? [...here] : [...s].map(Number);
    onChange({...value, picked: [...value.picked.filter(i => !here.has(i)), ...now].sort((a, b) => a - b)});
  };
  let long = lines.reduce((a, l) => a + (on.has(l.idx) ? l.t1 - l.t0 : 0), 0);
  let these = value.keep === 'these';
  return (
    <>
      <Picker label="Lines you pick" value={value.keep} onChange={k => onChange({...value, keep: k as CutChoice['keep']})} styles={style({width: 320})}>
        <PickerItem id="others">Are left out</PickerItem>
        <PickerItem id="these">Are all that stays</PickerItem>
      </Picker>
      <SearchField label="Find lines" value={find} onChange={setFind} styles={style({width: 320})} />
      <ListView aria-label="Lines of the transcript" items={shown} dependencies={[value.keep]} selectionMode="multiple" selectedKeys={new Set(shown.filter(l => on.has(l.idx)).map(l => l.idx))}
        onSelectionChange={pick} styles={style({width: 'full'})} UNSAFE_style={{height: 280}}
        renderEmptyState={() => <p className={muted}>No line has those words.</p>}>
        {l => (
          <ListViewItem id={l.idx} textValue={l.text}>
            <Text>{l.text}</Text>
            <Text slot="description">{[clock(l.t0), l.speaker].filter(Boolean).join(' · ')}</Text>
          </ListViewItem>
        )}
      </ListView>
      <p className={muted} role="status">
        {value.picked.length ? `${plural(value.picked.length, 'line')} ${these ? 'stay' : 'left out'}${these && value.picked.length === 1 ? 's' : ''}, ${clock(long)} of speech` : 'No lines picked yet. Hold Shift to pick several in a row.'}
      </p>
      <Checkbox isSelected={value.shorten} onChange={shorten => onChange({...value, shorten})}>Shorten long silences</Checkbox>
      {value.shorten && (
        <NumberField label="Longest silence (seconds)" value={value.quiet} minValue={0.2} maxValue={600} step={0.1} onChange={quiet => onChange({...value, quiet: quiet || 1})}
          description="Where nobody speaks for longer, this much is left. Music and applause count as silence too." />
      )}
    </>
  );
}
