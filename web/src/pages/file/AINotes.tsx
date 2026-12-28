// AI notes for one recording (or a collection, or a person): run a workflow (summary, action items,
// chapters...), watch it write, and keep every result in this tab's history.
import {useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {download} from '../../download';
import {Text} from '@react-spectrum/s2/Text';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Delete from '@react-spectrum/s2/icons/Delete';
import Download from '@react-spectrum/s2/icons/Download';
import {del, get, post, useApi, Doc, DocSummary} from '../../api';
import {ago, dateTime, plural} from '../../format';
import {useJob} from '../../jobs';
import {useInfo} from '../../App';
import {AIButton} from '../../components/SetUpAI';
import {JobProgress} from '../../components/bits';
import {Markdown} from '../../components/Markdown';
import {Section} from '../../components/Page';

interface Workflow {
  name: string;
  title: string;
  description: string;
  source: string;
}

export function AINotes({run, listUrl, defaultWorkflow = 'summary', onRan, only}: {
  run: (workflow: string) => Promise<{job: string}>;
  listUrl: string;
  defaultWorkflow?: string;
  onRan?: () => void;
  only?: string[];
}) {
  let {info} = useInfo();
  let flows = useApi<Workflow[]>('/api/ai/workflows');
  let docs = useApi<DocSummary[]>(listUrl);
  let [workflow, setWorkflow] = useState(defaultWorkflow);
  let [open, setOpen] = useState<Doc | null>(null);
  let job = useJob(j => {
    docs.reload();
    onRan?.();
    if (j.status === 'done' && j.result?.doc_id) {
      get<Doc>(`/api/docs/${j.result.doc_id}`).then(setOpen, () => {});
    }
  });
  let list = (flows.data || []).filter(f => !only || only.includes(f.name));
  let ready = info?.ai.ready;
  return (
    <div className={style({display: 'grid', gridTemplateColumns: {default: ['1fr'], lg: ['minmax(0, 2fr)', 'minmax(240px, 1fr)']}, gap: 32})}>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 16, minWidth: 0})}>
        <div className={style({display: 'flex', gap: 12, alignItems: 'end', flexWrap: 'wrap'})}>
          <Picker label="Workflow" value={workflow} onChange={k => setWorkflow(String(k))} styles={style({width: 280})}
            description={list.find(f => f.name === workflow)?.description}>
            {list.map(f => <PickerItem key={f.name} id={f.name}>{f.title}</PickerItem>)}
          </Picker>
          <AIButton isDisabled={!ready || job.running} onPress={() => job.start(() => run(workflow))}>Write it</AIButton>
        </div>
        {!ready && <p className={style({font: 'body-sm', color: 'neutral-subdued', margin: 0})}>Set up an AI provider in Settings to write notes ({info?.ai.problem}).</p>}
        <JobProgress job={job} title={list.find(f => f.name === workflow)?.title || 'Writing'} onCancel={job.cancel} />
        {job.running && job.text && <Markdown text={job.text} />}
        {open && !job.running && (
          <article className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
            <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
              <h2 className={style({font: 'title', margin: 0, flexGrow: 1})}>{open.title}</h2>
              <span className={style({font: 'ui-xs', color: 'neutral-subdued'})}>{dateTime(open.created)}{open.model ? `, ${open.model}` : ''}</span>
              <Button variant="secondary" size="S" onPress={() => download(`/api/docs/${open.id}/download`)}><Download /><Text>Markdown</Text></Button>
            </div>
            <Markdown text={open.content} />
          </article>
        )}
      </div>
      <Section title="History" description={docs.data ? plural(docs.data.length, 'note') : undefined}>
        {!docs.data?.length && <p className={style({font: 'body-sm', color: 'neutral-subdued', margin: 0})}>What the AI writes is kept here.</p>}
        <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
          {(docs.data || []).map(d => (
            <div key={d.id} className={style({display: 'flex', gap: 4, alignItems: 'center'})}>
              <button type="button" onClick={() => get<Doc>(`/api/docs/${d.id}`).then(setOpen)}
                className={style({flexGrow: 1, textAlign: 'start', backgroundColor: {default: 'transparent'}, borderWidth: 0, padding: 8, borderRadius: 'default', cursor: 'pointer', color: 'neutral'})}>
                <span className={style({display: 'block', font: 'ui-sm', fontWeight: 'bold'})}>{d.title}</span>
                <span className={style({font: 'ui-xs', color: 'neutral-subdued'})}>{ago(d.created)}{d.model ? `, ${d.model}` : ''}</span>
              </button>
              <ActionButton isQuiet size="S" aria-label={`Delete ${d.title}`} onPress={async () => {
                await del(`/api/docs/${d.id}`);
                if (open?.id === d.id) {
                  setOpen(null);
                }
                docs.reload();
                ToastQueue.neutral('Deleted', {timeout: 2000});
              }}><Delete /></ActionButton>
            </div>
          ))}
        </div>
      </Section>
    </div>
  );
}

export function runOnFile(fileId: number) {
  return (workflow: string) => post('/api/ai/run', {file_id: fileId, workflow});
}
