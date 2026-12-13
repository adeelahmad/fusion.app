// Datasets › Topics (ADR-092): every topic of the open namespace as a word cloud (bigger: more of your library is
// about it), with a grid underneath to pick several. A topic opens its own page (the datasets made about it); picking
// topics and pressing Generate dataset shows their grounded data to look over first (TopicRunPage). The ontology's
// topics that flows keep to are managed below (OntologyTopics).
import {useEffect, useMemo, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import Sparkle from '@react-spectrum/s2/icons/MagicWand';
import {post, useApi} from '../api';
import {plural} from '../format';
import {useEvents} from '../events';
import {navigate} from '../router';
import {useTheme} from '../theme';
import {ErrorNote, Loading} from '../components/Page';
import {layout} from '../components/WordCloud';

export type CloudTopic = {ref: string; name: string; text: string; kind: string; weight: number; runs: number};
export type RunInfo = {
  id: number; topics: {ref: string; name: string; text: string}[]; state: string;
  settings: {models: string[]; samples: number; grounded: boolean; prompt: string} | null;
  sources: DatasetBit; dataset: DatasetBit | null; made: number; error: string | null; created: number; updated: number;
};
export type DatasetBit = {
  slug: string; title: string; version: number | null; state?: string | null;
  counts: {kept: number; dropped: number; review: number; total: number} | null;
};

export const KIND_WORDS: Record<string, string> = {thing: 'In the graph', topic: 'A topic of yours', group: 'A group in the graph', words: 'Your words'};

export const topicHref = (ref: string) => `/datasets/topic/${encodeURIComponent(ref)}`;
export const runHref = (id: number) => `/datasets/make/${id}`;

const LIGHT = ['#257de0', '#2370cd', '#1757ac', '#0e3d7e'];
const DARK = ['#9dc8f7', '#84b9f3', '#6aabf1', '#519ced'];
const PICKED = '#d7373f';

/** Starts a run about these topics (their grounded data, to look over) and goes to it. */
export async function startRun(refs: string[]) {
  try {
    let r = await post<{run: RunInfo}>('/api/topic-data/runs', {topics: refs});
    navigate(runHref(r.run.id));
  } catch (e: any) {
    ToastQueue.negative(e.message, {timeout: 10000});
  }
}

export default function TopicsTab() {
  let res = useApi<{topics: CloudTopic[]}>('/api/topic-data/topics?limit=1000');
  let [picked, setPicked] = useState<string[]>([]);
  let [filter, setFilter] = useState('');
  let [busy, setBusy] = useState(false);
  useEvents(ev => {
    if (ev?.type === 'topic-data') {
      res.reload();
    }
  });
  let topics = res.data?.topics || [];
  let shown = useMemo(() => {
    let f = filter.trim().toLowerCase();
    return f ? topics.filter(t => t.text.toLowerCase().includes(f)) : topics;
  }, [topics, filter]);
  let toggle = (r: string) => setPicked(p => p.includes(r) ? p.filter(x => x !== r) : [...p, r]);
  let generate = async () => {
    setBusy(true);
    await startRun(picked);
    setBusy(false);
  };
  return (
    <>
      <section className="fu-section" data-attn="high" aria-label="Topics">
        <div className="fu-sechead">
          <div>
            <h2 className="fu-h2">Topics</h2>
            <span className="fu-secdesc">
              Everything your library is about, in the namespace that’s open: the bigger, the more of it. Click a topic to see the datasets made
              about it; tick several in the grid and press Generate dataset to make one about them, from your own data.
            </span>
          </div>
          <div className="fu-secactions">
            <Button variant="accent" isDisabled={!picked.length} isPending={busy} onPress={generate}>
              <Sparkle /><Text>{picked.length ? `Generate dataset (${picked.length})` : 'Generate dataset'}</Text>
            </Button>
          </div>
        </div>
        <ErrorNote error={res.error} onRetry={res.reload} />
        {res.loading && !res.data && <Loading />}
        {res.data && !topics.length && (
          <p className="fu-muted">
            No topics yet. They come from the graph (people, places and things your recordings and files mention), the topics you add below,
            and the graph’s groups: index some files, or add a topic.
          </p>
        )}
        {topics.length > 0 && <TopicCloud topics={shown.slice(0, 150)} picked={picked} />}
        {topics.length > 0 && (
          <>
            <div className="fu-row" style={{justifyContent: 'space-between', flexWrap: 'wrap', gap: 8}}>
              <SearchField label="Find a topic" value={filter} onChange={setFilter} UNSAFE_style={{maxWidth: 360}} />
              <span className="fu-muted">
                {picked.length ? `${plural(picked.length, 'topic')} picked` : `${plural(topics.length, 'topic')}`}
                {picked.length > 0 && <> · <a href="#" onClick={e => { e.preventDefault(); setPicked([]); }}>clear</a></>}
              </span>
            </div>
            <TopicGrid topics={shown} picked={picked} toggle={toggle} />
          </>
        )}
      </section>
    </>
  );
}

/** The cloud: a topic's size says its weight; a picked one is red. Clicking opens its page. */
export function TopicCloud({topics, picked, height = 320}: {topics: CloudTopic[]; picked: string[]; height?: number}) {
  let [box, setBox] = useState<HTMLDivElement | null>(null);
  let [width, setWidth] = useState(720);
  let {dark} = useTheme();
  useEffect(() => {
    if (!box) {
      return;
    }
    let ro = new ResizeObserver(e => setWidth(Math.max(280, Math.floor(e[0].contentRect.width))));
    ro.observe(box);
    return () => ro.disconnect();
  }, [box]);
  let byWord = useMemo(() => new Map(topics.map(t => [t.ref, t])), [topics]);
  let placed = useMemo(() => {
    let top = Math.max(1, ...topics.map(t => t.weight));
    // (each word carries its topic's key, so two topics of one name both show)
    let words = topics.map(t => ({word: t.name, count: t.weight, files: t.runs, weight: Math.sqrt(Math.max(0, t.weight) / top) * 0.85 + 0.05, ref: t.ref}));
    return layout(words, width, height).map(p => ({...p, t: byWord.get((p as unknown as {ref: string}).ref)!}));
  }, [topics, width, height, byWord]);
  let ramp = dark ? DARK : LIGHT;
  return (
    <div ref={setBox} style={{width: '100%'}}>
      <svg width={width} height={height} role="list" aria-label="Topics as a word cloud">
        {placed.filter(p => p.t).map(p => {
          let on = picked.includes(p.t.ref);
          return (
            <g key={p.t.ref} role="listitem">
              <title>{`${p.t.text}: weight ${p.t.weight.toLocaleString()}${p.t.runs ? `, ${plural(p.t.runs, 'dataset')} made` : ''}`}</title>
              <text x={p.x + p.w / 2} y={p.y + p.h * 0.8} textAnchor="middle" fontSize={p.size} fontWeight={600}
                fill={on ? PICKED : ramp[Math.min(ramp.length - 1, Math.floor(p.weight * ramp.length))]}
                tabIndex={0} role="link" aria-label={`${p.t.name}, open its page`}
                style={{cursor: 'pointer', fontFamily: 'adobe-clean-spectrum-vf, adobe-clean-variable, adobe-clean, system-ui, sans-serif'}}
                onClick={() => navigate(topicHref(p.t.ref))}
                onKeyDown={e => {
                  if (e.key === 'Enter' || e.key === ' ') {
                    e.preventDefault();
                    navigate(topicHref(p.t.ref));
                  }
                }}>
                {p.t.name}
              </text>
            </g>
          );
        })}
      </svg>
    </div>
  );
}

function TopicGrid({topics, picked, toggle}: {topics: CloudTopic[]; picked: string[]; toggle: (r: string) => void}) {
  let [all, setAll] = useState(false);
  let rows = all ? topics : topics.slice(0, 200);
  return (
    <div className="fu-rscroll">
      <table className="fu-rtable fu-topicgrid" aria-label="Topics to pick">
        <thead>
          <tr>
            <th style={{width: 44}}><span className="fu-sr">Pick</span></th>
            <th>Topic</th>
            <th>From</th>
            <th style={{textAlign: 'end'}}>Weight</th>
            <th style={{textAlign: 'end'}}>Datasets</th>
          </tr>
        </thead>
        <tbody>
          {rows.map(t => (
            <tr key={t.ref} aria-selected={picked.includes(t.ref)} onClick={e => {
              if ((e.target as HTMLElement).closest('a,label,input')) {
                return;
              }
              toggle(t.ref);
            }} style={{cursor: 'pointer'}}>
              <td><Checkbox aria-label={`Pick ${t.name}`} isSelected={picked.includes(t.ref)} onChange={() => toggle(t.ref)} /></td>
              <td>
                <a href={topicHref(t.ref)} onClick={e => { e.preventDefault(); navigate(topicHref(t.ref)); }}><b>{t.name}</b></a>
                {t.text !== t.name && <div className="fu-muted" style={{fontSize: '.8125rem', maxWidth: '70ch'}}>{t.text}</div>}
              </td>
              <td className="fu-muted">{KIND_WORDS[t.kind] || t.kind}</td>
              <td style={{textAlign: 'end', fontVariantNumeric: 'tabular-nums'}}>{t.weight.toLocaleString()}</td>
              <td style={{textAlign: 'end', fontVariantNumeric: 'tabular-nums'}}>{t.runs ? t.runs.toLocaleString() : ''}</td>
            </tr>
          ))}
        </tbody>
      </table>
      {!all && topics.length > rows.length && (
        <Button variant="secondary" size="S" onPress={() => setAll(true)}>{`Show all ${topics.length.toLocaleString()}`}</Button>
      )}
    </div>
  );
}
