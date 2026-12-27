// Run a workflow on the files picked (one, or everything a search found): choose it, start it, see the run.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post, useApi} from '../api';
import {ErrorNote} from '../components/Page';
import type {FlowSummary} from '../flows/model';
import {plural} from '../format';
import {navigate} from '../router';

export function RunOnFiles({refs, title}: {refs: () => Promise<string[]>; title: string}) {
  let list = useApi<{flows: FlowSummary[]}>('/api/flows');
  let [flow, setFlow] = useState<string | null>(null);
  let [busy, setBusy] = useState(false);
  let [error, setError] = useState('');
  let flows = (list.data?.flows || []).filter(f => !f.broken && !f.problems.length);
  return (
    <Dialog size="S">
      {({close}) => (
        <>
          <Heading slot="title">Run a workflow</Heading>
          <Content>
            <p style={{marginTop: 0}}>{title}</p>
            <Picker label="Workflow" placeholder="Choose one" value={flow} onChange={k => setFlow(String(k))}>
              {flows.map(f => <PickerItem key={f.id} id={f.id} textValue={f.title || f.id}>{f.title || f.id}</PickerItem>)}
            </Picker>
            <ErrorNote error={error || list.error} />
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isDisabled={!flow} isPending={busy} onPress={async () => {
              setBusy(true);
              setError('');
              try {
                let ids = await refs();
                let r = await post<{run: string}>(`/api/flows/${encodeURIComponent(flow!)}/runs`, {scope: {by: 'ids', ids}});
                ToastQueue.positive(`Started on ${plural(ids.length, 'file')}`, {
                  timeout: 6000, actionLabel: 'See the run', shouldCloseOnAction: true, onAction: () => navigate(`/workflows/runs/${encodeURIComponent(r.run)}`)
                });
                close();
              } catch (e: any) {
                setError(e.message);
              } finally {
                setBusy(false);
              }
            }}>Run it</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
