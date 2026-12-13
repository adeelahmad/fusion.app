// One topic's page (ADR-092): the topic, and every dataset made about it (each run that picked it: what the models
// wrote, and the passages they were grounded in), with Generate to make another.
import {Button} from '@react-spectrum/s2/Button';
import {Text} from '@react-spectrum/s2/Text';
import Sparkle from '@react-spectrum/s2/icons/MagicWand';
import {useState} from 'react';
import {useApi} from '../api';
import {ago, plural} from '../format';
import {useEvents} from '../events';
import {navigate} from '../router';
import {Empty, ErrorNote, Loading} from '../components/Page';
import {DatasetBit, KIND_WORDS, RunInfo, runHref, startRun} from '../datasets/Topics';
import {ThingPage} from '../thing/ThingPage';
import '../flows/flows.css';
import '../datasets/datasets.css';

type One = {ref: string; name: string; text: string; kind: string; weight: number; runs: RunInfo[]};

export const RUN_STATES: Record<string, [string, string]> = {
  review: ['Data to look over', 'info'], making: ['Generating', 'info'], made: ['Made', 'good'], failed: ['Didn’t finish', 'warn']
};

function link(href: string, label: string) {
  return <a href={href} onClick={e => { e.preventDefault(); navigate(href); }}>{label}</a>;
}

export function DatasetLine({d, what}: {d: DatasetBit; what: string}) {
  let href = `/datasets/${encodeURIComponent(d.slug)}`;
  let c = d.counts;
  return (
    <div className="fu-row" style={{gap: 8, flexWrap: 'wrap'}}>
      <span className="fu-muted" style={{minWidth: 90}}>{what}</span>
      {link(href, d.title || d.slug)}
      {d.version != null && <span className="fu-status" data-tone={d.state === 'frozen' ? 'good' : 'info'}>{`v${d.version}${d.state === 'frozen' ? ', frozen' : ', a draft'}`}</span>}
      {c && <span className="fu-muted">{`${plural(c.kept, 'row')} kept${c.review ? `, ${c.review.toLocaleString()} to look over` : ''}${c.dropped ? `, ${c.dropped.toLocaleString()} dropped` : ''}`}</span>}
    </div>
  );
}

export function RunCard({r}: {r: RunInfo}) {
  let [label, tone] = RUN_STATES[r.state] || [r.state, 'info'];
  return (
    <div className="fu-card fu-pad" style={{display: 'flex', flexDirection: 'column', gap: 6}}>
      <div className="fu-row" style={{gap: 8, justifyContent: 'space-between', flexWrap: 'wrap'}}>
        <div className="fu-row" style={{gap: 8, flexWrap: 'wrap'}}>
          <b>{r.topics.map(t => t.name).join(', ')}</b>
          <span className="fu-status" data-tone={tone}>{label}</span>
          <span className="fu-muted">{`started ${ago(r.created)}`}</span>
        </div>
        <Button size="S" variant="secondary" onPress={() => navigate(runHref(r.id))}>{r.state === 'review' ? 'Continue' : 'Open'}</Button>
      </div>
      {r.dataset && <DatasetLine d={r.dataset} what="Samples" />}
      <DatasetLine d={r.sources} what="Grounded in" />
      {r.settings && (
        <span className="fu-muted" style={{fontSize: '.875rem'}}>
          {`${r.settings.samples} each from ${r.settings.models.join(', ')}, ${r.settings.grounded ? 'grounded in your data' : 'general topic'}`}
        </span>
      )}
      {r.error && <span className="fu-muted" style={{fontSize: '.875rem'}}>{r.error}</span>}
    </div>
  );
}

export default function TopicPage({id}: {id: string}) {
  // a thing of the graph gets the three-pane page (ADR-095); words, ontology topics and groups keep this one
  return /^e[1-9][0-9]*$/.test(id) ? <GraphTopic id={id} /> : <WordsTopic id={id} />;
}

function GraphTopic({id}: {id: string}) {
  let res = useApi<One>(`/api/topic-data/topic?ref=${encodeURIComponent(id)}`);
  let [busy, setBusy] = useState(false);
  useEvents(ev => {
    if (ev?.type === 'topic-data' || ev?.type === 'dataset') {
      res.reload();
    }
  });
  let runs = res.data?.runs || [];
  return (
    <ThingPage nid={id} title={res.data?.name}
      crumbs={<>{link('/datasets', 'Datasets')}<span aria-hidden>›</span>{link('/datasets/topics', 'Topics')}<span aria-hidden>›</span></>}
      actions={<Button variant="accent" isPending={busy} onPress={async () => {
        setBusy(true);
        await startRun([id]);
        setBusy(false);
      }}><Sparkle /><Text>Generate dataset</Text></Button>}
      below={(
        <section aria-label="Datasets about this topic" style={{display: 'flex', flexDirection: 'column', gap: 10}}>
          <h2 className="fu-h2" style={{margin: 0}}>Datasets about it</h2>
          {!runs.length ? (
            <span className="fu-muted">None yet. Press Generate dataset: you look over this topic’s data from your library first, then pick the models.</span>
          ) : (
            <div className="fu-dslist">{runs.map(r => <RunCard key={r.id} r={r} />)}</div>
          )}
        </section>
      )} />
  );
}

function WordsTopic({id}: {id: string}) {
  let res = useApi<One>(`/api/topic-data/topic?ref=${encodeURIComponent(id)}`);
  let [busy, setBusy] = useState(false);
  useEvents(ev => {
    if (ev?.type === 'topic-data' || ev?.type === 'dataset') {
      res.reload();
    }
  });
  let t = res.data;
  if (!t) {
    return <div className="fu-page">{res.loading ? <Loading /> : <ErrorNote error={res.error} onRetry={res.reload} />}</div>;
  }
  let made = t.runs.filter(r => r.dataset);
  return (
    <div className="fu-page">
      <div className="fu-head">
        <div>
          <div className="fu-crumbs">
            {link('/datasets', 'Datasets')}<span aria-hidden>›</span>{link('/datasets/topics', 'Topics')}<span aria-hidden>›</span>
            <span aria-current="page">{t.name}</span>
          </div>
          <h1 className="fu-h1">{t.name}</h1>
          <p className="fu-sub">{[KIND_WORDS[t.kind] || t.kind, `weight ${t.weight.toLocaleString()}`, plural(made.length, 'dataset')].join(' · ')}</p>
          {t.text !== t.name && <p className="fu-muted" style={{margin: '4px 0 0', maxWidth: '75ch'}}>{t.text}</p>}
        </div>
        <div className="fu-actions">
          <Button variant="accent" isPending={busy} onPress={async () => {
            setBusy(true);
            await startRun([t.ref]);
            setBusy(false);
          }}><Sparkle /><Text>Generate dataset</Text></Button>
        </div>
      </div>
      <section className="fu-section" data-attn="medium" aria-label="Datasets about this topic">
        <div className="fu-sechead">
          <div>
            <h2 className="fu-h2">Datasets about it</h2>
            <span className="fu-secdesc">Every dataset made about this topic, alone or with others, newest first: the samples the models wrote, and the passages of your library they were grounded in.</span>
          </div>
        </div>
        {!t.runs.length ? (
          <Empty title="None yet">Press Generate dataset: you look over this topic’s data from your library first, then pick the models.</Empty>
        ) : (
          <div className="fu-dslist">{t.runs.map(r => <RunCard key={r.id} r={r} />)}</div>
        )}
      </section>
    </div>
  );
}
