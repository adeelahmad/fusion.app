// Garbled lines: the notice above the transcript, and the repair dialog (which steps, which tools are here).
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {CheckboxGroup} from '@react-spectrum/s2/CheckboxGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post, useApi} from '../../api';
import {plural} from '../../format';
import {useJob} from '../../jobs';
import {JobProgress} from '../../components/bits';

export interface Garbled {
  lines: {idx: number; t0: number; t1: number; text: string; score: number; reasons: string[]}[];
  mode: string;
  steps: string[];
  all_steps: {id: string; label: string}[];
}

const TOOL_NAMES: Record<string, string> = {cathar: 'cathar', audiomaister: 'AudiomAIster', cleantake: 'CleanTake', lavasr: 'LavaSR', isolate: 'Voice isolation model', ffmpeg: 'ffmpeg'};

export function GarbledNotice({g, onRepair, onDismiss}: {g: Garbled; onRepair: () => void; onDismiss: () => void}) {
  if (!g.lines.length || g.mode === 'off') {
    return null;
  }
  return (
    <div role="status" className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap', padding: 12, borderRadius: 'lg', backgroundColor: 'notice-subtle'})}>
      <span className={style({font: 'ui', flexGrow: 1})}>
        {plural(g.lines.length, 'line')} {g.lines.length === 1 ? 'reads' : 'read'} garbled ({g.lines.slice(0, 3).map(l => `“${l.text.slice(0, 32)}${l.text.length > 32 ? '…' : ''}”`).join(', ')}{g.lines.length > 3 ? '…' : ''}).
        {g.mode === 'auto' ? ' They are repaired after each watched run.' : ' Clean their audio and hear them again?'}
      </span>
      <Button size="S" variant="accent" onPress={onRepair}>Repair…</Button>
      <Button size="S" variant="secondary" onPress={onDismiss}>Not now</Button>
    </div>
  );
}

export function RepairDialog({fileId, g, onDone}: {fileId: number; g: Garbled; onDone: () => void}) {
  let tools = useApi<Record<string, any>>('/api/repair/tools');
  let [steps, setSteps] = useState<string[]>(g.steps);
  let [always, setAlways] = useState(false);
  let job = useJob(j => {
    if (j.status === 'done') {
      let r = j.result || {};
      ToastQueue.positive(`${plural(r.changed || 0, 'line')} repaired of ${plural((r.lines || []).length, 'garbled line')}`, {timeout: 5000});
      onDone();
    }
  });
  let install = useJob(() => tools.reload());
  let t = tools.data || {};
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">Repair {plural(g.lines.length, 'garbled line')}</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
              <span className={style({font: 'body-sm'})}>
                Each line's clip goes through these steps, is heard again with the same model, and changes only if the new words read clearly better. Undo it from History.
              </span>
              <CheckboxGroup label="Steps, in order" value={steps} onChange={setSteps}>
                {g.all_steps.map(s => <Checkbox key={s.id} value={s.id}>{s.label}</Checkbox>)}
              </CheckboxGroup>
              <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
                <span className={style({font: 'detail-sm', color: 'neutral-subdued'})}>Tools here</span>
                {Object.entries(TOOL_NAMES).map(([k, name]) => t[k] && (
                  <div key={k} className={style({display: 'flex', alignItems: 'center', gap: 8, font: 'body-sm', flexWrap: 'wrap'})}>
                    <StatusLight variant={t[k].path ? 'positive' : 'neutral'} size="S">{name}</StatusLight>
                    <span className={style({color: 'neutral-subdued', flexGrow: 1})}>{t[k].path ? t[k].about : `not here: ${t[k].install}`}</span>
                    {!t[k].path && k === 'cathar' && (
                      <Button size="S" variant="secondary" isPending={install.running} onPress={() => install.start(() => post('/api/repair/tools/install', {tool: k}))}>Install</Button>
                    )}
                  </div>
                ))}
                {(t.custom || []).map((c: any) => (
                  <StatusLight key={c.name} variant="positive" size="S">{`${c.name} (${c.step})`}</StatusLight>
                ))}
              </div>
              <JobProgress job={install} title="Installing" onCancel={install.cancel} />
              <Checkbox isSelected={always} onChange={setAlways}>From now on, repair garbled lines after each watched run without asking</Checkbox>
              <JobProgress job={job} title="Repairing" onCancel={job.cancel} />
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Close</Button>
            <Button variant="accent" isDisabled={!steps.length || job.running} isPending={job.running}
              onPress={() => job.start(() => post(`/api/files/${fileId}/repair`, {steps, always, idxs: g.lines.map(l => l.idx)}))}>Repair</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
