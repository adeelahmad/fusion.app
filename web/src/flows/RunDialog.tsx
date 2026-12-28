// Starting a flow by hand: what it runs over (everything, a collection, a search, recordings you choose), how urgent
// it is, and a dry run first (how many items each step would get, and how many are done already). The same dialog
// previews only (the editor's Dry run). Each step can be switched off for this run only (the flow is unchanged): it
// and what depends on it are skipped. POST /api/flows/{id}/runs.
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Radio, RadioGroup} from '@react-spectrum/s2/RadioGroup';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {ApiError, Collection, get, post, SearchResponse} from '../api';
import {plural} from '../format';
import {navigate} from '../router';
import {PlanPreview, Problem, problemTodo, Scope} from './model';
import './flows.css';

type By = 'all' | 'collection' | 'search' | 'ids';

/** What went wrong starting (or previewing) a run, and what to do. */
export function problemsOf(e: unknown): {message: string; problems: Problem[]} {
  let err = e as ApiError;
  let problems: Problem[] = Array.isArray(err?.data?.problems) ? err.data.problems : [];
  let message = err?.status === 503
    ? 'The flow engine isn’t running here. Turn it on in Engine settings (on the Flows page), then restart Fusion.'
    : err?.message || String(e);
  return {message, problems};
}

export function ProblemList({problems, onShow}: {problems: Problem[]; onShow?: (p: Problem) => void}) {
  if (!problems.length) {
    return null;
  }
  return (
    <ul className="fu-problems">
      {problems.map((p, i) => (
        <li key={i}>
          <b>{p.message}</b>
          {problemTodo(p) && <span>{problemTodo(p)}</span>}
          {onShow && <button type="button" onClick={() => onShow(p)}>Show it</button>}
        </li>
      ))}
    </ul>
  );
}

export function RunDialog({flow, name, preview, version, dirty, names, builtin}: {
  flow: string; name: string; preview?: boolean; version?: number; dirty?: boolean;
  /** the steps' names by id (the preview's rows) */
  names?: Record<string, string>;
  builtin?: boolean;
}) {
  let [by, setBy] = useState<By>('all');
  let [collection, setCollection] = useState<string | null>(null);
  let [q, setQ] = useState('');
  let [pickQ, setPickQ] = useState('');
  let [found, setFound] = useState<SearchResponse['results']>([]);
  let [chosen, setChosen] = useState<Map<number, string>>(new Map());
  let [collections, setCollections] = useState<Collection[] | null>(null);
  let [priority, setPriority] = useState('normal');
  let [busy, setBusy] = useState('');
  let [plan, setPlan] = useState<PlanPreview | null>(null);
  let [error, setError] = useState<{message: string; problems: Problem[]} | null>(null);
  let [steps, setSteps] = useState<{id: string; label: string}[]>([]);
  let [off, setOff] = useState<Set<string>>(new Set());

  useEffect(() => {
    get<{flow: {nodes?: {id: string; step: string; title?: string}[]}}>(`/api/flows/${encodeURIComponent(flow)}`)
      .then(r => setSteps((r.flow?.nodes || []).map(n => ({id: n.id, label: names?.[n.id] || n.title || n.step || n.id}))), () => {});
  }, [flow]);

  useEffect(() => {
    get<Collection[]>('/api/collections').then(setCollections, () => setCollections([]));
  }, []);
  useEffect(() => {
    if (by !== 'ids' || !pickQ.trim()) {
      setFound([]);
      return;
    }
    let ctl = new AbortController();
    let t = setTimeout(() => {
      get<SearchResponse>(`/api/search?q=${encodeURIComponent(pickQ.trim())}&per_page=30`, ctl.signal)
        .then(r => setFound(r.results || []), () => {});
    }, 250);
    return () => {
      clearTimeout(t);
      ctl.abort();
    };
  }, [by, pickQ]);
  useEffect(() => setPlan(null), [by, collection, q, chosen]);

  let scope: Scope | null = by === 'all' ? {by: 'all'}
    : by === 'collection' ? (collection ? {by: 'collection', id: Number(collection)} : null)
    : by === 'search' ? (q.trim() ? {by: 'search', q: q.trim()} : null)
    : chosen.size ? {by: 'ids', ids: [...chosen.keys()].map(id => `m${id}`)} : null;
  let missing = by === 'collection' ? 'Choose a collection.' : by === 'search' ? 'Write what to search for.' : by === 'ids' ? 'Choose at least one recording.' : '';

  let dry = async () => {
    if (!scope) {
      return;
    }
    setBusy('dry');
    setError(null);
    try {
      let r = await post<{preview: PlanPreview}>(`/api/flows/${encodeURIComponent(flow)}/runs`, {scope, dry_run: true, limit: 1000});
      setPlan(r.preview);
    } catch (e) {
      setError(problemsOf(e));
    } finally {
      setBusy('');
    }
  };
  let start = async (close: () => void) => {
    if (!scope) {
      return;
    }
    setBusy('run');
    setError(null);
    try {
      let body: Record<string, unknown> = {scope};
      if (off.size) {
        body.off = [...off];
      }
      if (priority === 'first') {
        body.priority = 30;
      } else if (priority === 'background') {
        body.backfill = true;
      }
      let r = await post<{run: string}>(`/api/flows/${encodeURIComponent(flow)}/runs`, body);
      ToastQueue.positive(`${name}: started`, {timeout: 2500});
      close();
      navigate(`/workflows/runs/${encodeURIComponent(r.run)}`);
    } catch (e) {
      setError(problemsOf(e));
    } finally {
      setBusy('');
    }
  };

  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">{preview ? `Dry run: ${name}` : `Run ${name}`}</Heading>
          <Content>
            <div className="fu-scope">
              {preview && dirty && (
                <InlineAlert variant="notice">
                  <Heading>{`This previews version ${version ?? ''}, the one saved`}</Heading>
                  <Content>Your changes aren’t in it: save first to preview them.</Content>
                </InlineAlert>
              )}
              {builtin && !preview && (
                <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>
                  Run by hand, this flow puts the recordings it runs over first in the watcher’s queue, as Add to queue does, and follows them there.
                </span>
              )}
              <RadioGroup label="What it runs over" value={by} onChange={v => setBy(v as By)} orientation="horizontal">
                <Radio value="all">Everything</Radio>
                <Radio value="collection">A collection</Radio>
                <Radio value="search">A search</Radio>
                <Radio value="ids">Recordings you choose</Radio>
              </RadioGroup>
              {by === 'collection' && (
                collections && !collections.length
                  ? <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>No collections yet: make one on Collections, or run over a search.</span>
                  : (
                    <Picker label="Collection" value={collection} onChange={k => setCollection(k == null ? null : String(k))} isRequired
                      placeholder={collections ? 'Choose one' : 'Loading…'} styles={style({maxWidth: 420})}>
                      {(collections || []).map(c => <PickerItem key={c.id} id={String(c.id)}>{`${c.name} (${plural(c.members, 'recording')})`}</PickerItem>)}
                    </Picker>
                  )
              )}
              {by === 'search' && (
                <TextField label="Search for" value={q} onChange={setQ} isRequired autoFocus styles={style({maxWidth: 520})}
                  description="The words and rules you'd type on Search (speaker:John year:2024 …): every recording it finds." />
              )}
              {by === 'ids' && (
                <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
                  <SearchField label="Find recordings" value={pickQ} onChange={setPickQ} autoFocus styles={style({maxWidth: 520})} />
                  {(found.length > 0 || chosen.size > 0) && (
                    <div className="fu-pickrows" role="group" aria-label="Recordings">
                      {[...chosen.entries()].filter(([id]) => !found.some(f => f.id === id)).map(([id, label]) => (
                        <label key={`c${id}`}><input type="checkbox" checked onChange={() => {
                          let next = new Map(chosen);
                          next.delete(id);
                          setChosen(next);
                        }} />{label}</label>
                      ))}
                      {found.map(r => (
                        <label key={r.id}>
                          <input type="checkbox" checked={chosen.has(r.id)} onChange={e => {
                            let next = new Map(chosen);
                            if (e.target.checked) {
                              next.set(r.id, r.title || r.name);
                            } else {
                              next.delete(r.id);
                            }
                            setChosen(next);
                          }} />
                          {r.title || r.name}
                        </label>
                      ))}
                    </div>
                  )}
                  <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>
                    {chosen.size ? `${plural(chosen.size, 'recording')} chosen` : 'Search, then tick the ones to run over.'}
                  </span>
                </div>
              )}
              {!preview && (
                <Picker label="How soon" value={priority} onChange={k => setPriority(String(k))} styles={style({maxWidth: 420})}>
                  <PickerItem id="first">Before other work</PickerItem>
                  <PickerItem id="normal">As usual (after what you started earlier)</PickerItem>
                  <PickerItem id="background">In the background (after everything else)</PickerItem>
                </Picker>
              )}
              {!preview && steps.length > 1 && (
                <fieldset className="fu-pickrows" aria-label="Steps in this run">
                  <legend className={style({font: 'body-sm', fontWeight: 'bold'})}>Steps in this run</legend>
                  {steps.map(s => (
                    <label key={s.id}>
                      <input type="checkbox" checked={!off.has(s.id)} onChange={e => {
                        let next = new Set(off);
                        if (e.target.checked) {
                          next.delete(s.id);
                        } else {
                          next.add(s.id);
                        }
                        setOff(next);
                      }} />
                      {s.label}
                    </label>
                  ))}
                  <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>
                    {off.size ? `${plural(off.size, 'step')} off for this run only: skipped, with what depends on ${off.size === 1 ? 'it' : 'them'}. The flow stays as it is.` : 'Untick a step to skip it this time.'}
                  </span>
                </fieldset>
              )}
              {plan && <Preview plan={plan} names={names} />}
              {error && (
                <InlineAlert variant="negative">
                  <Heading>{preview ? 'The dry run didn’t work' : 'The run didn’t start'}</Heading>
                  <Content>
                    <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
                      <span>{error.message}</span>
                      <ProblemList problems={error.problems} />
                    </div>
                  </Content>
                </InlineAlert>
              )}
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Close</Button>
            <Button variant={preview ? 'accent' : 'secondary'} isDisabled={!scope} isPending={busy === 'dry'} onPress={dry}>
              {plan ? 'Dry run again' : 'Dry run'}
            </Button>
            {!preview && <Button variant="accent" isDisabled={!scope} isPending={busy === 'run'} onPress={() => start(close)}>Start the run</Button>}
          </ButtonGroup>
          {!scope && missing && <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>{missing}</span>}
        </>
      )}
    </Dialog>
  );
}

function Preview({plan, names}: {plan: PlanPreview; names?: Record<string, string>}) {
  // (the flow's own order where its steps' names are known, the ones it starts with first)
  let order = Object.keys(names || {});
  let rank = (id: string) => (order.includes(id) ? order.indexOf(id) : order.length);
  let rows = Object.entries(plan.nodes || {}).sort(([a, x], [b, y]) => Number(y.entry) - Number(x.entry) || rank(a) - rank(b));
  return (
    <div className="fu-preview" role="region" aria-label="Dry run">
      <b>{`Looked at ${plural(plan.resources, 'resource')}${plan.truncated ? ' (the first ones only)' : ''}: the flow takes ${plan.taken.toLocaleString()}.`}</b>
      <table>
        <thead><tr><th>Step</th><th className="fu-n">Items</th><th className="fu-n">Done before</th></tr></thead>
        <tbody>
          {rows.map(([id, n]) => (
            <tr key={id}>
              <td>{names?.[id] || id}{n.entry ? '' : ' (at most)'}</td>
              <td className="fu-n">{n.items.toLocaleString()}</td>
              <td className="fu-n">{n.entry ? n.cached.toLocaleString() : '–'}</td>
            </tr>
          ))}
        </tbody>
      </table>
      <span className="fu-muted">“Done before” is work already done for the same bytes: it isn’t done again. Nothing has run.</span>
    </div>
  );
}
