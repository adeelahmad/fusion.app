// How much the AI may do before it asks you (ADR-129, ADR-154): Ask for everything, Autopilot or Allow everything.
// One mode for the whole app, picked in the assistant's header and in every Ask conversation.
import {useEffect, useState} from 'react';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {AssistantMode, MODE_LABELS, setMode} from './assistant';

const CHANGED = 'fusion.mode';

/** The mode as every picker on the page has it: a change in one shows in the others. */
export function useMode(): [AssistantMode | null, (m: AssistantMode) => void] {
  let [mode, set] = useState<AssistantMode | null>(null);
  useEffect(() => {
    let on = (e: Event) => set((e as CustomEvent<AssistantMode>).detail);
    window.addEventListener(CHANGED, on);
    return () => window.removeEventListener(CHANGED, on);
  }, []);
  return [mode, set];
}

const tell = (m: AssistantMode) => window.dispatchEvent(new CustomEvent(CHANGED, {detail: m}));

export function ModePicker({mode}: {mode: AssistantMode}) {
  let change = async (m: AssistantMode) => {
    tell(m);
    try {
      await setMode(m);
      if (m === 'everything') {
        ToastQueue.neutral('Allow everything is on: the AI won’t ask before deleting or spending. Budgets still apply.', {timeout: 8000});
      }
    } catch (e: any) {
      tell(mode);
      ToastQueue.negative(`The mode didn’t change: ${e.message}`, {timeout: 8000});
    }
  };
  return (
    <Picker aria-label="Permission mode" size="S" value={mode} onChange={k => change(k as AssistantMode)} styles={style({width: 180})}>
      {(['ask', 'autopilot', 'everything'] as AssistantMode[]).map(m => <PickerItem key={m} id={m}>{MODE_LABELS[m]}</PickerItem>)}
    </Picker>
  );
}

export function ModeWarning({mode}: {mode: AssistantMode | null}) {
  return mode === 'everything'
    ? <p className="fu-assist-warn" role="note">Allow everything: nothing asks first, not even deletes or paid steps.</p> : null;
}
