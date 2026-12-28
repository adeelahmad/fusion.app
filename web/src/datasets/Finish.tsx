// Finish and use: a dataset's versions. The newest is a draft until you finish it (freeze): then it never changes,
// its digest names exactly its kept examples, and it can be exported, trained on, or opened in OpenRefine or Label
// Studio. Advanced adds who decided what (History).
import {useState} from 'react';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {Button} from '@react-spectrum/s2/Button';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import Add from '@react-spectrum/s2/icons/Add';
import Download from '@react-spectrum/s2/icons/Download';
import Share from '@react-spectrum/s2/icons/Share';
import Lock from '@react-spectrum/s2/icons/Lock';
import {post, qs, useApi} from '../api';
import {ago, dateTime, plural, size} from '../format';
import {download} from '../download';
import {setParams} from '../router';
import {ErrorNote, Loading} from '../components/Page';
import {BY_WORDS, DatasetSummary, Decision, ExportInfo, shortDigest, SPLIT_WORDS, VersionInfo} from './model';
import GymDialog from './GymDialog';
import HubPublish from './HubPublish';
import Names from './Names';
import {RefineBar} from './RefineTab';

const enc = encodeURIComponent;

export default function Finish({d, v, versions, draft, advanced, onChanged}: {
  d: DatasetSummary; v: VersionInfo; versions: VersionInfo[]; draft: VersionInfo | undefined; advanced: boolean; onChanged: () => void;
}) {
  return (
    <div className="fu-dslist">
      <VersionBar d={d} v={v} versions={versions} draft={draft} onChanged={onChanged} />
      {v.state !== 'frozen' && <Names slug={d.slug} onChanged={onChanged} />}
      <ExportTab d={d} v={v} onChanged={onChanged} />
      {advanced && <RefineBar slug={d.slug} version={v.version} onBack={b => {
        onChanged();
        setParams({v: String(b.version.version)});
      }} />}
    </div>
  );
}

function VersionBar({d, v, versions, draft, onChanged}: {
  d: DatasetSummary; v: VersionInfo; versions: VersionInfo[]; draft: VersionInfo | undefined; onChanged: () => void;
}) {
  let [asking, setAsking] = useState<'' | 'freeze' | 'freeze-drop'>('');
  let [busy, setBusy] = useState(false);
  let c = v.counts;
  let freeze = async (dropWaiting: boolean) => {
    setBusy(true);
    try {
      let r = await post<{digest: string; counts: {kept: number}}>(`/api/datasets/${enc(d.slug)}/versions/${v.version}/freeze`, {drop_waiting: dropWaiting});
      ToastQueue.positive(`Version ${v.version} is finished: ${plural(r.counts.kept, 'example')}, digest ${shortDigest(r.digest)}. Anything waiting for it goes on now.`, {timeout: 6000});
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(`It wasn’t finished: ${e.message}`);
    } finally {
      setBusy(false);
    }
  };
  let newVersion = async () => {
    try {
      let r = await post<{version: VersionInfo}>(`/api/datasets/${enc(d.slug)}/versions`, {});
      ToastQueue.positive(`Version ${r.version.version} is started, with version ${v.version}’s examples`, {timeout: 5000});
      setParams({v: String(r.version.version), tab: 'examples'});
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  return (
    <section className="fu-section" data-attn="high" aria-label="Version">
      <div className="fu-dsbar">
        <Picker label="Version" labelPosition="side" selectedKey={String(v.version)} onSelectionChange={k => setParams({v: String(k)})}>
          {versions.map(x => <PickerItem key={String(x.version)} id={String(x.version)}>{`Version ${x.version}${x.state === 'frozen' ? ' (finished)' : ' (being made)'}`}</PickerItem>)}
        </Picker>
        <span className="fu-status" data-tone={v.state === 'frozen' ? 'good' : 'info'}>{v.state === 'frozen' ? <><Lock />Finished</> : 'Being made'}</span>
        <span className="fu-grow" style={{flex: 1}} />
        {v.state !== 'frozen' && (
          <Button variant="accent" isPending={busy} onPress={() => setAsking(c.review > 0 ? 'freeze-drop' : 'freeze')}>
            <Lock /><Text>{`Finish version ${v.version}`}</Text>
          </Button>
        )}
        {v.state === 'frozen' && !draft && <Button variant="secondary" onPress={newVersion}><Add /><Text>Start a new version</Text></Button>}
      </div>
      <div className="fu-dskpis">
        <Kpi label="Kept" n={c.kept} detail={Object.entries(c.splits || {}).sort(([a], [b]) => splitOrder(a) - splitOrder(b))
          .map(([k, n]) => `${SPLIT_WORDS[k] || k} ${n}`).join(' · ') || 'none yet'} />
        <Kpi label="To check" n={c.review} detail={c.review ? 'keep or throw them out before finishing' : 'nothing waits'} />
        <Kpi label="Thrown out" n={c.dropped} detail="left out of this version" />
        <div className="fu-kpi">
          <span className="fu-kpilabel">{v.state === 'frozen' ? 'Digest' : 'Made'}</span>
          {v.state === 'frozen' ? <span className="fu-dsdigest" title="The SHA-256 over its rows' digests and splits: the same rows always give the same digest">{v.digest}</span>
            : <span className="fu-kpidetail">{v.created ? `started ${ago(v.created)}` : ''}{v.recipe?.runs?.length ? ` · ${plural(v.recipe.runs.length, 'flow run')}` : ''}</span>}
          {v.state === 'frozen' && <span className="fu-kpidetail">{`finished ${dateTime(v.frozen)}${v.checked === false ? ' · its rows no longer give this digest' : ''}`}</span>}
        </div>
      </div>
      <DialogContainer onDismiss={() => setAsking('')}>
        {asking === 'freeze' && (
          <AlertDialog title={`Finish version ${v.version}?`} primaryActionLabel="Finish it" cancelLabel="Not yet" onPrimaryAction={() => freeze(false)}>
            {`Its ${plural(c.kept, 'kept example')} become this version for good: it never changes again, so training on it always gives the same result. New examples go into a new version.`}
          </AlertDialog>
        )}
        {asking === 'freeze-drop' && (
          <AlertDialog variant="warning" title={`${plural(c.review, 'example')} still wait for you`} primaryActionLabel="Finish without them" cancelLabel="Look at them first"
            onPrimaryAction={() => freeze(true)}>
            {`Finishing now leaves them out of version ${v.version} (they’re thrown out, and that’s recorded). To keep any, check them first under Examples.`}
          </AlertDialog>
        )}
      </DialogContainer>
    </section>
  );
}

function splitOrder(s: string) {
  let i = ['train', 'validation', 'test'].indexOf(s);
  return i < 0 ? 99 : i;
}

function Kpi({label, n, detail}: {label: string; n: number; detail?: string}) {
  return (
    <div className="fu-kpi">
      <span className="fu-kpilabel">{label}</span>
      <span className="fu-kpinum">{n.toLocaleString()}</span>
      {detail && <span className="fu-kpidetail">{detail}</span>}
    </div>
  );
}

function ExportTab({d, v, onChanged}: {d: DatasetSummary; v: VersionInfo; onChanged: () => void}) {
  let info = useApi<{version: VersionInfo}>(`/api/datasets/${enc(d.slug)}/versions/${v.version}`);
  let [busy, setBusy] = useState('');
  let [publishing, setPublishing] = useState(false);
  let [gym, setGym] = useState(false);
  let exports: ExportInfo[] = info.data?.version.exports || [];
  let formats = d.exporters || [{format: 'jsonl', title: 'JSON Lines'}];
  let run = async (format: string, title: string) => {
    setBusy(format);
    try {
      let r = await post<{export: {files: {rows: number}[]; dir: string; already: boolean}}>(`/api/datasets/${enc(d.slug)}/versions/${v.version}/export`, {format});
      let n = r.export.files.reduce((a, f) => a + f.rows, 0);
      ToastQueue.positive(r.export.already ? `The ${title} export is there already, as it was written`
        : `Exported ${plural(n, 'row')} as ${title} to ${r.export.dir}, read back and checked`, {timeout: 6000});
      info.reload();
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy('');
    }
  };
  if (v.state !== 'frozen') {
    return (
      <section className="fu-section" data-attn="medium">
        <b>Finish the version to export it</b>
        <span className="fu-muted">{`Version ${v.version} is still being made. Finish it first, so the file always matches it. Download (top right) gives you its examples as they are now.`}</span>
      </section>
    );
  }
  return (
    <section className="fu-section" data-attn="low" aria-label="Exports">
      <div className="fu-dsbar">
        {formats.map(f => (
          <Button key={f.format} variant="secondary" isPending={busy === f.format} onPress={() => run(f.format, f.title)}>
            <Download /><Text>{`Export as ${f.title}`}</Text>
          </Button>
        ))}
        <Button variant="secondary" onPress={() => setPublishing(true)}><Share /><Text>Publish to Hugging Face</Text></Button>
        <Button variant="secondary" onPress={() => setGym(true)}><Text>Package to license</Text></Button>
        <span className="fu-muted">A file per part (train, validation, test), written in full, then read back and checked. Parquet holds the pictures too, and opens in Hugging Face, pandas and DuckDB.</span>
      </div>
      <DialogContainer onDismiss={() => setPublishing(false)}>
        {publishing && <HubPublish slug={d.slug} version={v.version} />}
      </DialogContainer>
      <DialogContainer onDismiss={() => setGym(false)}>
        {gym && <GymDialog slug={d.slug} version={v.version} />}
      </DialogContainer>
      <ErrorNote error={info.error} onRetry={info.reload} />
      {exports.map(e => (
        <div key={e.id} className="fu-card fu-pad">
          <div className="fu-row">
            <b>{formats.find(f => f.format === e.format)?.title || e.format}</b>
            <span className="fu-status" data-tone={e.state === 'done' ? 'good' : 'bad'}>{e.state === 'done' ? 'Written and checked' : 'Failed'}</span>
            <span className="fu-muted">{e.at ? dateTime(e.at) : ''}</span>
          </div>
          {e.error && <div style={{color: 'var(--fu-bad)'}}>{e.error}</div>}
          <div className="fu-mono">{e.dir}</div>
          <div className="fu-dsfiles">
            {(e.files || []).map(f => (
              <div key={f.name}>
                <span>{SPLIT_WORDS[f.split] || f.split}</span>
                <span className="fu-muted">{`${f.name} · ${plural(f.rows, 'row')} · ${size(f.bytes)}`}</span>
                {e.state === 'done' && (
                  <Button size="S" variant="secondary" onPress={() => download(`/api/datasets/${enc(d.slug)}/versions/${v.version}/exports/${e.format}/${enc(f.name)}`, `${d.slug}-v${v.version}-${f.name}`)}>
                    <Download /><Text>Download</Text>
                  </Button>
                )}
              </div>
            ))}
          </div>
        </div>
      ))}
      {!exports.length && !info.loading && <span className="fu-muted">Not exported yet.</span>}
    </section>
  );
}

export function HistoryTab({slug}: {slug: string}) {
  let res = useApi<{decisions: Decision[]}>(`/api/datasets/${enc(slug)}/decisions${qs({limit: 300})}`);
  let list = res.data?.decisions || [];
  return (
    <section className="fu-section" data-attn="low" aria-label="Decisions" data-flush>
      <ErrorNote error={res.error} onRetry={res.reload} />
      {res.loading && !res.data && <Loading />}
      {res.data && !list.length && <div className="fu-muted" style={{padding: 16}}>No decisions yet.</div>}
      {list.length > 0 && (
        <table className="fu-items" aria-label="Decisions">
          <colgroup><col style={{width: 170}} /><col style={{width: 110}} /><col style={{width: 90}} /><col /><col style={{width: 140}} /></colgroup>
          <thead><tr><th>When</th><th>Decision</th><th>Version</th><th>By, and why</th><th>Row</th></tr></thead>
          <tbody>
            {list.map(x => (
              <tr key={x.id}>
                <td>{dateTime(x.at)}</td>
                <td><span className="fu-status" data-tone={x.decision === 'keep' ? 'good' : undefined}>{x.decision === 'keep' ? 'Kept' : 'Dropped'}</span></td>
                <td>{x.version ?? ''}</td>
                <td>{BY_WORDS[x.by] || x.by}{x.note ? <div className="fu-why">{x.note}</div> : null}</td>
                <td className="fu-mono" title={x.digest || ''}>{shortDigest(x.digest)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </section>
  );
}
