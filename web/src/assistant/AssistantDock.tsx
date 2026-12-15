// The assistant, docked at the bottom of every page (ADR-129): one conversation that stays until you start a new
// one, where the AI does what you ask with Fusion's own actions as its tools. The permission mode shows (and
// changes) in its header; questions it asks wait there for your answer, even while the dock is closed.
import {useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Close from '@react-spectrum/s2/icons/Close';
import {AskPanel} from '../components/AskPanel';
import {navigate, useLocation} from '../router';
import {AssistantMode, MODE_LABELS, keep, kept, overview, setMode} from './assistant';
import './assistant.css';

const SUGGESTIONS = [
  'Find the documents about the lease and put them in a collection',
  'Clean my notes data: find PII and mask it, then make a dataset',
  'What models would I need to search my recordings better?',
  'Which workflows are on, and which failed this week?'
];

/** ⌘I on a Mac, Ctrl+I elsewhere: opens and closes the assistant. */
function isAssistantKey(e: KeyboardEvent, mac: boolean) {
  return (e.key === 'i' || e.key === 'I') && (mac ? e.metaKey && !e.ctrlKey : e.ctrlKey && !e.metaKey) && !e.altKey && !e.shiftKey;
}

export function AssistantDock() {
  let {pathname} = useLocation();
  let [state, setState] = useState(kept);
  let [mode, setModeState] = useState<AssistantMode | null>(null);
  let [pending, setPending] = useState(0);
  let mac = /Mac|iPhone|iPad/.test(navigator.platform || navigator.userAgent);

  let toggle = (open: boolean) => {
    setState(s => ({...s, open}));
    keep({open});
  };

  useEffect(() => {
    let key = (e: KeyboardEvent) => {
      if (isAssistantKey(e, mac)) {
        e.preventDefault();
        setState(s => {
          keep({open: !s.open});
          return {...s, open: !s.open};
        });
      }
    };
    window.addEventListener('keydown', key);
    return () => window.removeEventListener('keydown', key);
  }, [mac]);

  // the mode, and questions waiting while the dock is closed
  useEffect(() => {
    let alive = true;
    let look = () => overview().then(o => {
      if (alive) {
        setModeState(o.mode);
        setPending(o.pending.length);
      }
    }).catch(() => {});
    look();
    let t = window.setInterval(look, state.open ? 30000 : 10000);
    return () => {
      alive = false;
      window.clearInterval(t);
    };
  }, [state.open]);

  if (pathname === '/login') {
    return null;
  }

  let change = async (m: AssistantMode) => {
    let before = mode;
    setModeState(m);
    try {
      await setMode(m);
      if (m === 'everything') {
        ToastQueue.neutral('Allow everything is on: the assistant won’t ask before deleting or spending. Budgets still apply.', {timeout: 8000});
      }
    } catch (e: any) {
      setModeState(before);
      ToastQueue.negative(`The mode didn’t change: ${e.message}`, {timeout: 8000});
    }
  };

  if (!state.open) {
    return (
      <button type="button" className="fu-assist-launch" onClick={() => toggle(true)}
        aria-label={`Open the assistant${pending ? `: ${pending} question${pending === 1 ? '' : 's'} waiting` : ''} (${mac ? '⌘I' : 'Ctrl+I'})`}>
        <span aria-hidden>✦</span>
        <span>Assistant</span>
        {pending > 0 && <span className="fu-assist-badge" aria-hidden>{pending}</span>}
      </button>
    );
  }

  return (
    <section className="fu-assist" aria-label="Assistant" data-mode={mode || undefined}
      onKeyDown={e => {
        if (e.key === 'Escape' && !e.defaultPrevented) {
          toggle(false);
        }
      }}>
      <header className="fu-assist-head">
        <h2 className={style({font: 'title-sm', margin: 0})}>Assistant</h2>
        {mode && (
          <Picker aria-label="Permission mode" size="S" value={mode} onChange={k => change(k as AssistantMode)} styles={style({width: 180})}>
            {(['ask', 'autopilot', 'everything'] as AssistantMode[]).map(m => <PickerItem key={m} id={m}>{MODE_LABELS[m]}</PickerItem>)}
          </Picker>
        )}
        <div className={style({marginStart: 'auto', display: 'flex', gap: 4})}>
          <ActionButton size="S" isQuiet onPress={() => navigate(state.chat ? `/ask?chat=${state.chat}` : '/ask')}><Text>Full page</Text></ActionButton>
          <ActionButton size="S" isQuiet aria-label="Close the assistant" onPress={() => toggle(false)}><Close /></ActionButton>
        </div>
      </header>
      {mode === 'everything' && <p className="fu-assist-warn" role="note">Allow everything: nothing asks first, not even deletes or paid steps.</p>}
      <div className="fu-assist-body">
        <AskPanel assistant height="100%" chat={state.chat ?? undefined} suggestions={SUGGESTIONS}
          onChat={id => {
            if (id !== state.chat) {
              setState(s => ({...s, chat: id}));
              keep({chat: id});
            }
          }} />
      </div>
    </section>
  );
}
