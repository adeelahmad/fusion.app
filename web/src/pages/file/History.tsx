// History: every change to the transcript (by hand, by AI, reverts) and the versions kept along the way.
// A change can be reverted, a version compared with now and restored; both are themselves undoable.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Badge} from '@react-spectrum/s2/Badge';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Content} from '@react-spectrum/s2/Content';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import SaveFloppy from '@react-spectrum/s2/icons/SaveFloppy';
import Revert from '@react-spectrum/s2/icons/Revert';
import Compare from '@react-spectrum/s2/icons/Compare';
import {get, post, useApi} from '../../api';
import {ago, clock, dateTime, plural} from '../../format';
import {Loading, Section} from '../../components/Page';

interface Version {
  id: number;
  at: number;
  label: string;
  source: string;
  lines: number;
  chars: number;
}
interface Change {
  batch: string;
  at: number;
  source: string;
  edits: number;
  lines: number;
  undone: number | null;
  fields: string;
  sample: {idx: number; field: string; old: string; new: string}[];
}

const SOURCE: Record<string, [string, 'informative' | 'positive' | 'notice' | 'neutral' | 'indigo']> = {
  hand: ['by hand', 'neutral'], ai: ['AI fix', 'indigo'], revert: ['revert', 'notice'], restore: ['restore', 'notice'],
  auto: ['kept automatically', 'neutral'], original: ['as transcribed', 'positive'], subtitles: ['made elsewhere', 'informative']
};

export function History({fileId, onChanged}: {fileId: number; onChanged: () => void}) {
  let h = useApi<{versions: Version[]; changes: Change[]}>(`/api/files/${fileId}/history`);
  let [label, setLabel] = useState('');
  let [compare, setCompare] = useState<{v: Version; diffs: any[]} | null>(null);
  let done = () => {
    h.reload();
    onChanged();
  };
  if (!h.data) {
    return <Loading />;
  }
  let {versions, changes} = h.data;
  return (
    <div className={style({display: 'grid', gridTemplateColumns: {default: ['1fr'], lg: ['1fr', '1fr']}, gap: 32})}>
      <Section title="Changes" description="Newest first. Reverting puts the earlier words back as a new change.">
        {!changes.length && <p className={style({font: 'body-sm', color: 'neutral-subdued'})}>No changes yet: this is the transcript as it came out.</p>}
        {changes.map(c => {
          let [label, variant] = SOURCE[c.source] || [c.source, 'neutral'];
          return (
            <div key={c.batch} className={style({display: 'flex', flexDirection: 'column', gap: 8, padding: 12, borderRadius: 'lg', backgroundColor: 'base', borderWidth: 1, borderStyle: 'solid', borderColor: 'gray-200'})}>
              <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
                <Badge variant={variant as any} size="S">{label}</Badge>
                <span className={style({font: 'ui-sm'})}>{plural(c.lines, 'line')}{c.fields && c.fields !== 'text' ? ` (${c.fields.replace(',', ', ')})` : ''}</span>
                <span className={style({font: 'ui-sm', color: 'neutral-subdued'})} title={dateTime(c.at)}>{ago(c.at)}</span>
                {!!c.undone && <Badge variant="neutral" size="S">undone</Badge>}
                <span className={style({flexGrow: 1})} />
                {!c.undone && (
                  <ActionButton size="S" onPress={async () => {
                    try {
                      await post(`/api/files/${fileId}/changes/${c.batch}/revert`);
                      ToastQueue.positive('Reverted', {timeout: 3000});
                      done();
                    } catch (e: any) {
                      ToastQueue.negative(e.message);
                    }
                  }}><Revert /><Text>Revert</Text></ActionButton>
                )}
              </div>
              {c.sample.map((s, i) => (
                <div key={i} className={style({font: 'body-sm', display: 'flex', flexDirection: 'column', gap: 2})}>
                  <del className={style({color: 'negative-1000'})}>{s.old}</del>
                  <ins className={style({color: 'positive-1000', textDecoration: 'none'})}>{s.new}</ins>
                </div>
              ))}
            </div>
          );
        })}
      </Section>
      <Section title="Versions" description="Kept before every batch of changes, and whenever you save one."
        actions={
          <div className={style({display: 'flex', gap: 8, alignItems: 'end'})}>
            <TextField aria-label="Name for the version" placeholder="Name (optional)" value={label} onChange={setLabel} />
            <Button variant="secondary" onPress={async () => {
              await post(`/api/files/${fileId}/versions`, {label: label || 'Saved by hand'});
              setLabel('');
              h.reload();
            }}><SaveFloppy /><Text>Save a version</Text></Button>
          </div>
        }>
        {versions.map(v => {
          let [label, variant] = SOURCE[v.source] || [v.source, 'neutral'];
          return (
            <div key={v.id} className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap', padding: 12, borderRadius: 'lg', backgroundColor: 'base', borderWidth: 1, borderStyle: 'solid', borderColor: 'gray-200'})}>
              <div className={style({display: 'flex', flexDirection: 'column', gap: 2, flexGrow: 1})}>
                <span className={style({font: 'ui', fontWeight: 'bold'})}>{v.label}</span>
                <span className={style({font: 'ui-xs', color: 'neutral-subdued'})}>{dateTime(v.at)}, {plural(v.lines, 'line')}</span>
              </div>
              <Badge variant={variant as any} size="S">{label}</Badge>
              <ActionButton size="S" onPress={async () => {
                let d = await get(`/api/files/${fileId}/versions/${v.id}`);
                setCompare({v, diffs: d.differences});
              }}><Compare /><Text>Compare</Text></ActionButton>
            </div>
          );
        })}
      </Section>
      <DialogContainer onDismiss={() => setCompare(null)}>
        {compare && (
          <Dialog size="L">
            {({close}) => (
              <>
                <Heading slot="title">{compare.v.label} and now</Heading>
                <Content>
                  {!compare.diffs.length ? <p>The transcript is the same as this version.</p> : (
                    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
                      {compare.diffs.map((d: any) => (
                        <div key={d.idx} className={style({display: 'grid', gridTemplateColumns: ['auto', '1fr'], gap: 12})}>
                          <span className={style({font: 'code-xs', color: 'neutral-subdued'})}>{clock(d.t0)}</span>
                          <div className={style({display: 'flex', flexDirection: 'column', gap: 2, font: 'body-sm'})}>
                            <span><strong>Then:</strong> {d.then ?? '(not there)'}{d.speaker_then && d.speaker_then !== d.speaker_now ? ` [${d.speaker_then}]` : ''}</span>
                            <span><strong>Now:</strong> {d.now ?? '(deleted)'}{d.speaker_now && d.speaker_then !== d.speaker_now ? ` [${d.speaker_now}]` : ''}</span>
                          </div>
                        </div>
                      ))}
                    </div>
                  )}
                </Content>
                <ButtonGroup>
                  <Button variant="secondary" onPress={close}>Close</Button>
                  <Button variant="accent" isDisabled={!compare.diffs.length} onPress={async () => {
                    try {
                      let r = await post(`/api/files/${fileId}/versions/${compare.v.id}/restore`);
                      ToastQueue.positive(`Restored ${compare.v.label} (${plural(r.changed ?? 0, 'line')})`, {timeout: 4000});
                      close();
                      done();
                    } catch (e: any) {
                      ToastQueue.negative(e.message);
                    }
                  }}>Restore this version</Button>
                </ButtonGroup>
              </>
            )}
          </Dialog>
        )}
      </DialogContainer>
    </div>
  );
}
