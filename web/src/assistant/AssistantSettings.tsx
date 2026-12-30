// Settings › Assistant (ADR-129): how much the assistant may do without asking (the permission mode), and every
// action it has as a tool, with what each one risks.
import {useEffect, useState} from 'react';
import {Radio, RadioGroup} from '@react-spectrum/s2/RadioGroup';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {useApi} from '../api';
import {ActionInfo, AssistantMode, AssistantOverview, setMode} from './assistant';

export const ASSISTANT_ID = 'assistant';

const RISK_WORDS: Record<ActionInfo['risk'], string> = {
  read: 'Reads',
  local: 'This computer',
  change: 'Changes',
  destructive: 'Deletes or sends',
  paid: 'Costs money'
};

export function AssistantCard() {
  let o = useApi<AssistantOverview>('/api/assistant');
  let tools = useApi<{actions: ActionInfo[]; routes: number}>('/api/assistant/tools');
  let [mode, setModeState] = useState<AssistantMode | null>(null);
  useEffect(() => {
    if (o.data) {
      setModeState(o.data.mode);
    }
  }, [o.data]);
  if (!o.data) {
    return null;
  }
  let change = async (m: AssistantMode) => {
    let before = mode;
    setModeState(m);
    try {
      await setMode(m);
      ToastQueue.positive('Saved. It applies from the next step.', {timeout: 4000});
    } catch (e: any) {
      setModeState(before);
      ToastQueue.negative(`Not saved: ${e.message}`, {timeout: 8000});
    }
  };
  let areas = new Map<string, ActionInfo[]>();
  for (let a of tools.data?.actions || []) {
    areas.set(a.area, [...(areas.get(a.area) || []), a]);
  }
  return (
    <section id={ASSISTANT_ID} className="fu-section" data-attn="medium" aria-label="Assistant" style={{gap: 16, scrollMarginTop: 80}}>
      <h2 className={style({font: 'heading', margin: 0})}>Assistant</h2>
      <p className={style({font: 'body', margin: 0})}>
        The assistant at the bottom of every page does what you ask with Fusion’s own actions. Choose how much it may do before it asks you. Press {/Mac/.test(navigator.platform) ? '⌘I' : 'Ctrl+I'} to open it.
      </p>
      {mode && (
        <RadioGroup label="Permission mode" value={mode} onChange={v => change(v as AssistantMode)}>
          {o.data.modes.map(m => (
            <Radio key={m.id} value={m.id}>
              <span className={style({display: 'flex', flexDirection: 'column'})}>
                <span className={style({font: 'ui', fontWeight: 'bold'})}>{m.label}</span>
                <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>{m.about}</span>
              </span>
            </Radio>
          ))}
        </RadioGroup>
      )}
      <p className={style({font: 'body-sm', color: 'neutral-subdued', margin: 0})}>
        Whatever the mode, the assistant can’t answer approvals, change budgets, allow plugins or Python code, read secrets or change these settings: those stay yours.
      </p>
      <p className={style({font: 'body-sm', color: 'neutral-subdued', margin: 0})}>
        AI apps connected in Settings › MCP have the same actions if you let them. “Ask for everything” holds for them too; in the other modes they still ask before anything that deletes, sends, shares, costs money or changes settings.
      </p>
      {tools.data && (
        <details>
          <summary className={style({font: 'ui', cursor: 'pointer'})}>{`Its tools: ${tools.data.actions.length} actions, and ${tools.data.routes} routes of the API`}</summary>
          <div className={style({display: 'flex', flexDirection: 'column', gap: 12, marginTop: 8})}>
            {[...areas.entries()].map(([area, list]) => (
              <div key={area}>
                <h3 className={style({font: 'title-sm', margin: 0})}>{area}</h3>
                <ul className={style({margin: 0, paddingStart: 16})}>
                  {list.map(a => (
                    <li key={a.name} className={style({font: 'body-sm'})}>
                      <code>{a.name}</code>{` (${RISK_WORDS[a.risk]}${a.undo ? ', can be undone' : ''}): ${a.summary}`}
                    </li>
                  ))}
                </ul>
              </div>
            ))}
          </div>
        </details>
      )}
    </section>
  );
}
