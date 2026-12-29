// The knowledge graph of the whole archive: who talks with whom and what they talk about. Map: everything, a
// collection or a person; Possible doubles: names that may be one thing, to merge or tell apart; Groups: what hangs
// together, described by AI on request; Ask: questions answered from the recordings with their lines as sources;
// Changes to undo: merges (each undoable) and names you removed.
import {useState} from 'react';
import {Badge} from '@react-spectrum/s2/Badge';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Menu, MenuItem, MenuTrigger} from '@react-spectrum/s2/Menu';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {TextField} from '@react-spectrum/s2/TextField';
import {Tooltip, TooltipTrigger} from '@react-spectrum/s2/Tooltip';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Link} from '@react-spectrum/s2/Link';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {del, patch, post, useApi, Collection} from '../api';
import {ago, clock, date as fmtDate, plural, size as fmtSize} from '../format';
import {useJob} from '../jobs';
import {navigate, useLocation, setParams} from '../router';
import {Btn, MenuButton, PageHead, Pills, PopButton} from '../ui/fusion';
import {JobProgress} from '../components/bits';
import {ScopedGraph} from './graph/ScopedGraph';
import {NeedsAI} from '../components/SetUpAI';

interface Status {entities: number; relations: number; built: number; refined: number; waiting: number; linked: number; pairs: number; groups: number; bans: number; ai: boolean; auto: boolean; dbpedia_mode: string}

const GRAPH_TABS: [string, string][] = [['map', 'Explore'], ['groups', 'Groups'], ['claims', 'Claims'], ['ask', 'Ask'],
  ['same', 'Possible doubles'], ['history', 'Changes to undo']];

export function GraphPage() {
  let {params} = useLocation();
  let tab = params.get('tab') || 'map';
  let status = useApi<Status>('/api/graph/status');
  let s = status.data;
  let tabs: [string, string][] = GRAPH_TABS.map(([k, label]) => [k, k === 'same' && s?.pairs ? `${label} (${s.pairs})` : label]);
  return (
    <div className="fu-page fu-graphpage" data-width="full">
      <PageHead title="Graph" tabs={tabs} tab={tab} onTab={k => setParams({tab: k === 'map' ? null : k}, {replace: true})}
        sub={s ? `${plural(s.entities, 'name')} and ${plural(s.relations, 'link')} from ${plural(s.built, 'recording')}`
          + (s.refined ? `, ${s.refined} refined with AI` : '') + (s.linked ? `; ${s.linked} linked to DBpedia` : '') : undefined}
        actions={tab === 'map' ? <ScopePick /> : undefined} />
      {tab === 'map' && <MapTab />}
      {tab === 'same' && <DuplicatesTab onChanged={status.reload} />}
      {tab === 'groups' && <GroupsTab ai={!!s?.ai} />}
      {tab === 'claims' && <ClaimsTab ai={!!s?.ai} />}
      {tab === 'ask' && <AskTab ai={!!s?.ai} />}
      {tab === 'history' && <HistoryTab onChanged={status.reload} />}
    </div>
  );
}

/** What the map is of: everything, one collection or one person (a recording or a group when opened from one). */
function ScopePick() {
  let {params} = useLocation();
  let scope = params.get('scope') || 'all';
  let ref = params.get('ref') || '';
  let collections = useApi<Collection[]>('/api/collections');
  let voices = useApi<{voices: {name: string; auto?: number}[]}>('/api/voices');
  let [q, setQ] = useState('');
  let name = scope === 'all' ? 'Everything' : scope === 'collection' ? (collections.data || []).find(c => String(c.id) === ref)?.name || 'A collection'
    : scope === 'voice' ? ref : scope === 'file' ? `Recording ${ref}` : scope === 'group' ? `Group ${ref}` : ref;
  let needle = q.trim().toLowerCase();
  let pick = (sc: string | null, r: string | null, close: () => void) => {
    setParams({scope: sc, ref: r}, {replace: true});
    close();
  };
  return (
    <PopButton label={`Of: ${name}`} width={340} align="end" pressed={scope !== 'all'}>
      {close => (
        <>
          <input autoFocus className="fu-input" placeholder="Find a collection or a person" aria-label="Find a collection or a person" value={q}
            onChange={e => setQ(e.target.value)} />
          <div className={style({display: 'flex', flexDirection: 'column', maxHeight: 340, overflowY: 'auto'})}>
            <button type="button" className="fu-menuitem" onClick={() => pick(null, null, close)}><b>Everything</b>{scope === 'all' ? ' ✓' : ''}</button>
            {(collections.data || []).filter(c => !needle || c.name.toLowerCase().includes(needle)).length > 0 && <span className="fu-menutitle">Collections</span>}
            {(collections.data || []).filter(c => !needle || c.name.toLowerCase().includes(needle)).map(c => (
              <button key={`c${c.id}`} type="button" className="fu-menuitem" onClick={() => pick('collection', String(c.id), close)}>
                {c.name}{scope === 'collection' && ref === String(c.id) ? ' ✓' : ''}
              </button>
            ))}
            {(voices.data?.voices || []).filter(v => !needle || v.name.toLowerCase().includes(needle)).length > 0 && <span className="fu-menutitle">People</span>}
            {(voices.data?.voices || []).filter(v => !needle || v.name.toLowerCase().includes(needle)).slice(0, 80).map(v => (
              <button key={`v${v.name}`} type="button" className="fu-menuitem" onClick={() => pick('voice', v.name, close)}>
                {v.name}{scope === 'voice' && ref === v.name ? ' ✓' : ''}
              </button>
            ))}
          </div>
        </>
      )}
    </PopButton>
  );
}

function MapTab() {
  let {params} = useLocation();
  let scope = (params.get('scope') || 'all') as 'all' | 'collection' | 'voice' | 'file' | 'group';
  let ref = params.get('ref') || undefined;
  let pick = scope === 'all' ? 'all' : `${scope}:${ref}`;
  let at = params.get('at') || undefined;
  let find = params.get('q') || undefined;
  return <ScopedGraph key={`${pick} ${at || ''} ${find || ''}`} scope={scope} refId={ref} at={at} find={find} fill />;
}

interface DupPair {
  a: number; b: number; tier: string | null; rules: string[]; sim: number | null; shared_docs: number | null; shared_links: number | null;
  types: string | null; several: number | null; why: string | null; state: string; a_name: string; a_type: string; b_name: string;
  b_type: string; a_mentions: number; b_mentions: number; a_node: string; b_node: string;
}
interface DupPage {pairs: DupPair[]; total: number; tiers: Record<string, number>; page: number; per: number; computed: number | null; decided: number; rules: Record<string, string>}

const TIER_HELP: Record<string, string> = {
  A: 'Almost surely one thing: the same letters, or one is plainly the other’s short form',
  B: 'Likely: a rule below matched and the names are close',
  C: 'Maybe: close names that share recordings or connections'
};

/** Possible duplicates, KnowledgeEngine's way: tiers A (almost sure) to C (maybe), people apart from everything else,
 * the rules that matched, what the two share; same (merge, keeping the one you pick) or not the same, and take back. */
function DuplicatesTab({onChanged}: {onChanged: () => void}) {
  let [section, setSection] = useState<'people' | 'other'>('people');
  let [state, setState] = useState<'open' | 'same' | 'dismissed'>('open');
  let [page, setPage] = useState(1);
  let res = useApi<DupPage>(`/api/graph/duplicates?section=${section}&state=${state}&page=${page}&per=40`);
  let [busy, setBusy] = useState<string | null>(null);
  let d = res.data;
  let act = async (key: string, fn: () => Promise<any>, done?: (r: any) => void) => {
    setBusy(key);
    try {
      let r = await fn();
      done?.(r);
      res.reload();
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(null);
    }
  };
  let pages = d ? Math.max(1, Math.ceil(d.total / d.per)) : 1;
  let counts = (tiers: Record<string, number> | undefined) => {
    let t = tiers || {};
    let parts = [['A', 'strong'], ['B', 'possible'], ['C', 'weak']].filter(([k]) => t[k]).map(([k, w]) => `${t[k]} ${w}`);
    return parts.join(', ') || (d ? 'none' : '');
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      <div className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap'})}>
        <div role="group" aria-label="Which" className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
          {(['people', 'other'] as const).map(k => (
            <button key={k} type="button" className="fu-seg" aria-pressed={section === k} onClick={() => {
              setSection(k);
              setPage(1);
            }}>
              <b>{k === 'people' ? 'People' : 'Other'}</b>
              {section === k && d && state === 'open' && <span>{counts(d.tiers)}</span>}
            </button>
          ))}
        </div>
        <Pills label="Show" small value={state} onChange={k => {
          setState(k as 'open' | 'same' | 'dismissed');
          setPage(1);
        }} options={[['open', 'To decide'], ['same', 'Said the same'], ['dismissed', 'Said different']]} />
        <span className={style({flexGrow: 1})} />
        {d?.computed ? <span className="fu-muted">Checked {ago(d.computed)}</span> : null}
        <Btn disabled={!d?.decided || busy === 'undo'} onPress={() => act('undo', () => post('/api/graph/duplicates/undo'),
          () => ToastQueue.info('Taken back', {timeout: 2500}))}>Take back the last</Btn>
        <Btn disabled={busy === 'compute'} onPress={() => act('compute', () => post<{found: number}>('/api/graph/duplicates/compute'),
          r => ToastQueue.info(r.found ? `${plural(r.found, 'pair')} to look at` : 'Nothing new', {timeout: 3000}))}>
          {busy === 'compute' ? 'Checking…' : 'Check again'}
        </Btn>
      </div>
      <p className="fu-muted" style={{margin: 0, maxWidth: 860}}>
        Pairs that may be one thing under two names, strongest first. Same merges them into the name you keep (the other stays
        as another name for it, and Changes to undo can take it back); Different means they aren’t asked again.
      </p>
      {res.error && <p className={style({font: 'body', color: 'negative'})}>{res.error.message}</p>}
      {d && !d.pairs.length && (
        <div className="fu-card"><div className="fu-empty">
          <h2>{state === 'open' ? (d.computed ? 'Nothing to decide' : 'Not checked yet') : 'None yet'}</h2>
          <p>{state === 'open' ? (d.computed ? 'No two names here look like one thing.' : 'Check again looks for names that may be one thing.') : ''}</p>
        </div></div>
      )}
      {(d?.pairs || []).map(p => {
        let keepA = p.a_mentions >= p.b_mentions;
        let key = `${p.a}-${p.b}`;
        let strength = p.tier === 'A' ? 'Strong match' : p.tier === 'B' ? 'Possible match' : 'Weak match';
        let bars = p.tier === 'A' ? 3 : p.tier === 'B' ? 2 : 1;
        let why = [p.why, ...p.rules.map(r => d!.rules[r] || r)].filter(Boolean)[0];
        let facts = [p.shared_docs != null ? (p.shared_docs ? `${plural(p.shared_docs, 'shared recording')}` : 'No shared recording') : null,
          p.shared_links != null ? (p.shared_links ? `${plural(p.shared_links, 'shared link')}` : 'no shared link') : null].filter(Boolean).join(', ');
        return (
          <div key={key} className="fu-card fu-dupe">
            <span className="fu-match" title={p.tier ? TIER_HELP[p.tier] : undefined}>
              <span aria-hidden="true" className="fu-bars">{[1, 2, 3].map(k => <i key={k} data-on={k <= bars || undefined} />)}</span>
              {strength}
            </span>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 4, flexGrow: 1, minWidth: 0})}>
              <span>
                <b><a className="fu-plain" href={`/graph/node/${encodeURIComponent(p.a_node)}`}>{p.a_name}</a></b> <span className="fu-muted">({p.a_type})</span>
                {' and '}
                <b><a className="fu-plain" href={`/graph/node/${encodeURIComponent(p.b_node)}`}>{p.b_name}</a></b> <span className="fu-muted">({p.b_type})</span>
              </span>
              <span className="fu-muted" style={{fontSize: 15}}>{[why, facts].filter(Boolean).join('. ')}{why || facts ? '.' : ''}</span>
            </div>
            {p.a_type !== p.b_type && <span className="fu-chip fu-notice">◆ Types differ</span>}
            {state === 'open' && (
              <div className={style({display: 'flex', gap: 8, flexShrink: 0})}>
                <MenuButton small align="end" disabled={!!busy} title="They’re one thing: pick the name to keep"
                  items={[['a', `Keep “${keepA ? p.a_name : p.b_name}”`], ['b', `Keep “${keepA ? p.b_name : p.a_name}”`]]}
                  onPick={k => act(key + k, () => post(`/api/graph/duplicates/${p.a}/${p.b}`, {action: 'same',
                    keep: (k === 'a') === keepA ? p.a : p.b}))}>Same</MenuButton>
                <Btn small disabled={!!busy} onPress={() => act(key + 'n', () => post(`/api/graph/duplicates/${p.a}/${p.b}`, {action: 'different'}))}>Different</Btn>
              </div>
            )}
          </div>
        );
      })}
      {d && (
        <div className={style({display: 'flex', gap: 12, alignItems: 'center'})}>
          {pages > 1 && <Btn small disabled={page <= 1} onPress={() => setPage(page - 1)}>Previous</Btn>}
          <span className="fu-muted">{`Page ${page} of ${pages}.`}{d.total ? ` ${plural(d.total, 'pair')} in all.` : ''}</span>
          {pages > 1 && <Btn small disabled={page >= pages} onPress={() => setPage(page + 1)}>Next</Btn>}
        </div>
      )}
    </div>
  );
}

interface Group {
  id: number; level: number; parent: number | null; title: string; size: number; summarized: number; recs?: number; entities?: number;
  period_from?: number | null; period_to?: number | null; children?: number;
}
interface GroupStats {
  built: number; nodes: number; links: number; modularity: number; groups: number; loose_ends: number;
  levels: Record<string, {count: number; sizes: {min: number; median: number; p90: number; max: number}; multi_source: number; with_recordings: number}>;
  options: {max_size: number; min_size: number; max_levels: number; seed: number; recordings: boolean; resolution: number};
}

/** Groups (communities, hierarchical Leiden): how well the graph splits (modularity), each level's sizes, the groups as
 * a tree (a big group splits into smaller ones), each one's recordings and period, shown on the map or described by AI. */
function GroupsTab({ai}: {ai: boolean}) {
  let res = useApi<Group[]>('/api/graph/groups');
  let stats = useApi<GroupStats | Record<string, never>>('/api/graph/groups/stats');
  let [options, setOptions] = useState(false);
  let job = useJob(() => {
    res.reload();
    stats.reload();
  });
  let st = stats.data && 'modularity' in stats.data ? stats.data as GroupStats : null;
  let find = (opts?: Partial<GroupStats['options']>) => job.start(() => post('/api/graph/groups', opts || {}));
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12, paddingTop: 16})}>
      <div className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap'})}>
        <p className={style({font: 'body', margin: 0, flexGrow: 1, maxWidth: 760})}>
          People, things and recordings that hang together, found from who talks with whom and what they mention (Leiden,
          level by level: a big group is split again).
        </p>
        <Button variant="secondary" isPending={job.running} onPress={() => find()}>{res.data?.length ? 'Find groups again' : 'Find groups'}</Button>
        <ActionButton onPress={() => setOptions(true)}><Text>How…</Text></ActionButton>
      </div>
      <JobProgress job={job} title="Finding groups" />
      {st && (
        <div className={style({display: 'flex', gap: 24, flexWrap: 'wrap', font: 'ui-sm'})}>
          <Stat label="Groups" value={String(st.groups)} />
          <TooltipTrigger>
            <span><Stat label="Fit (modularity)" value={st.modularity.toFixed(3)} /></span>
            <Tooltip>How much more the groups link inside than chance would give: above 0.3 is a clear split.</Tooltip>
          </TooltipTrigger>
          <Stat label="In no group" value={String(st.loose_ends)} />
          {Object.entries(st.levels).map(([lv, l]) => (
            <Stat key={lv} label={`Level ${Number(lv) + 1}`} value={`${l.count} · ${l.sizes.min}–${l.sizes.max} (median ${l.sizes.median})`} />
          ))}
          <span className={muted}>{`found ${ago(st.built)}`}</span>
        </div>
      )}
      {res.data && !res.data.length && <p className={muted}>No groups yet.</p>}
      <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
        {(res.data || []).map(g => <GroupRow key={g.id} g={g} ai={ai} />)}
      </div>
      <DialogContainer onDismiss={() => setOptions(false)}>
        {options && <GroupOptions current={st?.options} onFind={o => find(o)} />}
      </DialogContainer>
    </div>
  );
}

function Stat({label, value}: {label: string; value: string}) {
  return (
    <span className={style({display: 'flex', flexDirection: 'column'})}>
      <span className={style({font: 'ui-xs', color: 'neutral-subdued'})}>{label}</span>
      <span className={style({font: 'ui', fontWeight: 'bold'})}>{value}</span>
    </span>
  );
}

function GroupRow({g, ai, depth = 0}: {g: Group; ai: boolean; depth?: number}) {
  let [open, setOpen] = useState(false);
  let period = g.period_from ? `${fmtDate(g.period_from)}${g.period_to && fmtDate(g.period_to) !== fmtDate(g.period_from) ? ` – ${fmtDate(g.period_to)}` : ''}` : '';
  return (
    <div className={card} style={{marginInlineStart: depth * 20}}>
      <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
        <button type="button" className={groupTitle} onClick={() => setOpen(!open)} aria-expanded={open}>
          {open ? '▾ ' : '▸ '}{g.title}
        </button>
        <span className={muted}>
          {plural(g.size, 'member')}{g.recs ? ` · ${plural(g.recs, 'recording')}` : ''}{period ? ` · ${period}` : ''}
          {g.children ? ` · splits into ${g.children}` : ''}{g.summarized ? ' · described' : ''}
        </span>
        <span className={style({flexGrow: 1})} />
        <ActionButton size="S" isQuiet onPress={() => navigate(`/graph?scope=group&ref=${g.id}`)}><Text>Show on the map</Text></ActionButton>
      </div>
      {open && <GroupDetail id={g.id} ai={ai} depth={depth} />}
    </div>
  );
}

function GroupDetail({id, ai, depth}: {id: number; ai: boolean; depth: number}) {
  let res = useApi<{group: Record<string, any>; members: {id: string; name: string; type: string; kind: string}[]; groups: Group[]}>(`/api/graph/groups/${id}`);
  let job = useJob(() => res.reload());
  let g = res.data?.group;
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      {g?.summary && <p className={style({font: 'body', margin: 0})}>{g.summary}</p>}
      <div>
        <Button size="S" variant="secondary" isDisabled={!ai} isPending={job.running}
          onPress={() => job.start(() => post(`/api/graph/groups/${id}/summary`))}>{g?.summary ? 'Describe again' : 'Describe with AI'}</Button>
      </div>
      <JobProgress job={job} title="Describing" />
      <p className={muted}>{(res.data?.members || []).slice(0, 80).map(m => m.name).join(', ')}{(res.data?.members.length || 0) > 80 ? '…' : ''}</p>
      {(res.data?.groups || []).map(x => <GroupRow key={x.id} g={x} ai={ai} depth={depth + 1} />)}
    </div>
  );
}

function GroupOptions({current, onFind}: {current?: GroupStats['options']; onFind: (o: GroupStats['options']) => void}) {
  let [o, setO] = useState<GroupStats['options']>(current || {max_size: 40, min_size: 3, max_levels: 4, seed: 42, recordings: true, resolution: 1});
  let set = (k: keyof GroupStats['options']) => (v: number) => setO({...o, [k]: Number.isNaN(v) ? o[k] : v});
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">How to find groups</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
              <NumberField label="Split a group bigger than" value={o.max_size} minValue={5} maxValue={5000} onChange={set('max_size')}
                description="A group with more members than this is split into smaller groups, a level down." />
              <NumberField label="Smallest group" value={o.min_size} minValue={2} maxValue={100} onChange={set('min_size')}
                description="Smaller ones are left as loose ends." />
              <NumberField label="Levels at most" value={o.max_levels} minValue={1} maxValue={8} onChange={set('max_levels')} />
              <NumberField label="Resolution" value={o.resolution} minValue={0.1} maxValue={5} step={0.1} onChange={set('resolution')}
                description="Higher: more, smaller groups. 1 is the usual." />
              <NumberField label="Seed" value={o.seed} minValue={0} maxValue={1000000} onChange={set('seed')}
                description="The same seed finds the same groups again." />
              <Checkbox isSelected={o.recordings} onChange={v => setO({...o, recordings: v})}>Recordings are members too (they join who speaks and what’s said)</Checkbox>
            </div>
          </Content>
          <div className={style({display: 'flex', justifyContent: 'end', gap: 8, paddingTop: 16})}>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" onPress={() => {
              onFind(o);
              close();
            }}>Find groups</Button>
          </div>
        </>
      )}
    </Dialog>
  );
}

interface Claim {
  id: number; media_id: number; idx: number; t: number | null; subject: string | null; object: string | null; subject_id: number | null;
  object_id: number | null; subject_name: string | null; object_name: string | null; type: string | null; claim: string; value: string | null;
  date: string | null; status: string; quote: string; said_by: string | null; model: string; title: string; dated: number | null;
}
interface ClaimPage {claims: Claim[]; total: number; page: number; per: number; statuses: Record<string, number>; types: {type: string; n: number}[]; recordings: number}

const STATUS_WORD: Record<string, string> = {true: 'Stated', false: 'Denied', suspected: 'Uncertain'};

/** Claims: what the recordings say is (or isn't, or might be) so, read by AI, each with the words that say it (claims
 * whose words aren't in the lines are dropped), who said it and where; your say on each is kept. */
function ClaimsTab({ai}: {ai: boolean}) {
  let [q, setQ] = useState('');
  let [status, setStatus] = useState('all');
  let [kind, setKind] = useState('');
  let [page, setPage] = useState(1);
  let res = useApi<ClaimPage>(`/api/graph/claims?${new URLSearchParams({q: q.trim(), status: status === 'all' ? '' : status, type: kind, page: String(page), per: '40'})}`);
  let job = useJob(() => res.reload());
  let d = res.data;
  let pages = d ? Math.max(1, Math.ceil(d.total / d.per)) : 1;
  let change = async (c: Claim, to: string | null) => {
    try {
      if (to) {
        await patch(`/api/graph/claims/${c.id}`, {status: to});
      } else {
        await del(`/api/graph/claims/${c.id}`);
      }
      res.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  let all = d ? Object.values(d.statuses).reduce((a, b) => a + b, 0) : 0;
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12, paddingTop: 16})}>
      <div className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap'})}>
        <p className={style({font: 'body', margin: 0, flexGrow: 1, maxWidth: 760})}>
          What the recordings say is so (or isn’t, or might be), read by AI. Each comes with the words that say it: a claim
          whose words aren’t in the lines is dropped.
        </p>
        <Button variant="secondary" isDisabled={!ai} isPending={job.running}
          onPress={() => job.start(() => post('/api/graph/claims/extract', {all: true, only_new: true}))}>Read the new recordings</Button>
        <MenuTrigger>
          <ActionButton isDisabled={!ai || job.running}><Text>More…</Text></ActionButton>
          <Menu onAction={() => {
            if (window.confirm('Read every recording’s claims again? Claims you marked keep your say.')) {
              job.start(() => post('/api/graph/claims/extract', {all: true}));
            }
          }}>
            <MenuItem id="all">Read them all again</MenuItem>
          </Menu>
        </MenuTrigger>
      </div>
      {!ai && <NeedsAI tone="negative">Reading claims needs AI.</NeedsAI>}
      <JobProgress job={job} title="Reading claims" />
      <div className={style({display: 'flex', gap: 12, alignItems: 'end', flexWrap: 'wrap'})}>
        <SearchField label="Words" size="S" value={q} onChange={v => {
          setQ(v);
          setPage(1);
        }} styles={style({width: 240})} />
        <SegmentedControl aria-label="Status" selectedKey={status} onSelectionChange={k => {
          setStatus(String(k));
          setPage(1);
        }}>
          <SegmentedControlItem id="all">{`All${all ? ` ${all}` : ''}`}</SegmentedControlItem>
          {['true', 'false', 'suspected'].map(k => (
            <SegmentedControlItem key={k} id={k}>{`${STATUS_WORD[k]}${d?.statuses[k] ? ` ${d.statuses[k]}` : ''}`}</SegmentedControlItem>
          ))}
        </SegmentedControl>
        {d && d.types.length > 0 && (
          <Picker label="Kind" size="S" selectedKey={kind || 'any'} onSelectionChange={k => {
            setKind(k === 'any' ? '' : String(k));
            setPage(1);
          }} styles={style({width: 180})}>
            {[<PickerItem key="any" id="any">Any kind</PickerItem>, ...d.types.map(t => <PickerItem key={t.type} id={t.type}>{`${t.type} (${t.n})`}</PickerItem>)]}
          </Picker>
        )}
        {d ? <span className={muted}>{`from ${plural(d.recordings, 'recording')} read so far`}</span> : null}
      </div>
      {res.error && <p className={style({font: 'body', color: 'negative'})}>{res.error.message}</p>}
      {d && !d.claims.length && <p className={muted}>{all ? 'None match.' : 'No claims read yet.'}</p>}
      {(d?.claims || []).map(c => (
        <div key={c.id} className={card}>
          <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'})}>
            <Badge size="S" variant={c.status === 'true' ? 'positive' : c.status === 'false' ? 'negative' : 'notice'}>{STATUS_WORD[c.status] || c.status}</Badge>
            {c.type && <span className={chip}>{c.type}</span>}
            <span className={style({font: 'body', fontWeight: 'bold'})}>{c.claim}</span>
            {c.model === 'you' && <span className={muted}>· your say</span>}
          </div>
          <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap', font: 'body-sm', alignItems: 'baseline'})}>
            {(c.subject_name || c.subject) && <span><span className={muted}>About </span>{c.subject_name || c.subject}</span>}
            {(c.object_name || c.object) && <span><span className={muted}>and </span>{c.object_name || c.object}</span>}
            {c.date && <span className={muted}>· when: {c.date}</span>}
            {c.value && <span className={muted}>· {c.value}</span>}
          </div>
          <div className={style({font: 'body-sm'})}>
            {c.said_by ? <b>{c.said_by}: </b> : null}<i>“{c.quote}”</i>{' '}
            <Link href={`/file/${c.media_id}?t=${Math.floor(c.t || 0)}`} isQuiet>{c.title}{c.t != null ? ` · ${clock(c.t)}` : ''}</Link>
            {c.dated ? <span className={muted}> · {fmtDate(c.dated)}</span> : null}
          </div>
          <div className={style({display: 'flex', gap: 4})}>
            {['true', 'false', 'suspected'].filter(k => k !== c.status).map(k => (
              <ActionButton key={k} size="S" isQuiet onPress={() => change(c, k)}><Text>{`Mark ${STATUS_WORD[k].toLowerCase()}`}</Text></ActionButton>
            ))}
            <ActionButton size="S" isQuiet onPress={() => change(c, null)}><Text>Remove</Text></ActionButton>
          </div>
        </div>
      ))}
      {d && pages > 1 && (
        <div className={style({display: 'flex', gap: 8, alignItems: 'center'})}>
          <ActionButton size="S" isDisabled={page <= 1} onPress={() => setPage(page - 1)}><Text>Previous</Text></ActionButton>
          <span className={muted}>{`Page ${page} of ${pages} · ${d.total} in all`}</span>
          <ActionButton size="S" isDisabled={page >= pages} onPress={() => setPage(page + 1)}><Text>Next</Text></ActionButton>
        </div>
      )}
    </div>
  );
}

const MODES: [string, string][] = [
  ['auto', 'Pick for me'], ['passages', 'The best matching lines'], ['local', 'The people and things named, and their connections'],
  ['global', 'An overview from the groups'], ['drift', 'Overview, then follow-up questions']
];

function AskTab({ai}: {ai: boolean}) {
  let [question, setQuestion] = useState('');
  let [mode, setMode] = useState('auto');
  let job = useJob();
  let r = job.result;
  let ask = (q: string) => {
    setQuestion(q);
    if (q.trim()) {
      job.start(() => post('/api/graph/ask', {question: q, mode}));
    }
  };
  let cites: any[] = r?.citations || [];
  let num = (src: string) => cites.findIndex(c => c.source === src) + 1;
  let next: string[] = r ? [...(r.followups || []), ...(r.suggestions || [])].filter((x: string) => x && x !== question).slice(0, 4) : [];
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16, maxWidth: 900})}>
      {!ai && <div className="fu-note"><NeedsAI>Asking needs an AI provider.</NeedsAI></div>}
      <form className="fu-askbox" onSubmit={e => {
        e.preventDefault();
        ask(question);
      }}>
        <input aria-label="Ask the graph" placeholder="Ask about the people, places and things in your recordings" value={question}
          onChange={e => setQuestion(e.target.value)} disabled={!ai} />
        <select className="fu-select" aria-label="How to answer" value={mode} onChange={e => setMode(e.target.value)}>
          {MODES.map(([k, l]) => <option key={k} value={k}>{l}</option>)}
        </select>
        <Btn primary type="submit" disabled={!ai || !question.trim() || job.running}>Ask</Btn>
      </form>
      {job.running && (
        <div className="fu-card" style={{padding: 20}}>
          <JobProgress job={job} title="Asking" />
        </div>
      )}
      {r && !job.running && (
        <div className="fu-card fu-answer">
          <p className="fu-answertext">
            {String(r.answer || '').split(/(\[S\d+\])/).map((part: string, i: number) => {
              let m = part.match(/^\[S(\d+)\]$/);
              if (!m) {
                return <span key={i}>{part}</span>;
              }
              let k = num(`S${m[1]}`);
              let c = cites[k - 1];
              return c ? <sup key={i}><a className="fu-link" href={`/file/${c.media_id}?t=${Math.floor(c.t || 0)}`}>{k}</a></sup> : null;
            })}
          </p>
          {cites.length > 0 && (
            <>
              <h2 className="fu-h2">Quotes</h2>
              <ol className="fu-quotes">
                {cites.map((c: any, k: number) => (
                  <li key={c.source}>
                    <span className="fu-qn">{k + 1}</span>
                    <div>
                      <div>“{c.who ? <b>{c.who}: </b> : null}{c.quote}”</div>
                      <div className="fu-muted" style={{fontSize: 14}}>
                        {c.file} at {clock(c.t || 0)}{c.dated ? ` · ${fmtDate(c.dated)}` : ''} · <span className="fu-ok">✓ Verified</span>{' '}
                        <a className="fu-link" style={{fontSize: 14}} href={`/file/${c.media_id}?t=${Math.floor(c.t || 0)}`}>Open</a>
                      </div>
                    </div>
                  </li>
                ))}
              </ol>
              <p className="fu-muted" style={{margin: 0, fontSize: 14}}>
                Verified means the quote is a line of its recording, word for word. A number appears only where a line backs it.
                {r.unverified_citations ? ` ${plural(r.unverified_citations, 'number')} pointed at nothing and ${r.unverified_citations === 1 ? 'was' : 'were'} left out.` : ''}
              </p>
            </>
          )}
          {next.length > 0 && (
            <>
              <b>Ask next</b>
              <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
                {next.map(q => <button key={q} type="button" className="fu-seg" onClick={() => ask(q)}><b>{q}</b></button>)}
              </div>
            </>
          )}
        </div>
      )}
    </div>
  );
}

interface Snapshot {id: number; name: string; description: string; created: number; entities: number; relations: number; evidence: number; bytes: number}

function Snapshots({onChanged}: {onChanged: () => void}) {
  let res = useApi<Snapshot[]>('/api/graph/snapshots');
  let [name, setName] = useState('');
  let [busy, setBusy] = useState<string | null>(null);
  let run = async (key: string, fn: () => Promise<any>, ok: string) => {
    setBusy(key);
    try {
      await fn();
      ToastQueue.positive(ok, {timeout: 3000});
      res.reload();
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(null);
    }
  };
  return (
    <section className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      <h3 className={sectionLabel}>Snapshots</h3>
      <p className={muted}>The whole graph as it is (names, connections, what’s said, merges, decisions, groups) kept to go back to. Recordings, transcripts and voices aren’t in it.</p>
      <div className={style({display: 'flex', gap: 8, alignItems: 'end'})}>
        <TextField label="Name" size="S" value={name} onChange={setName} styles={style({width: 260})} />
        <Button size="S" variant="secondary" isDisabled={!name.trim()} isPending={busy === 'take'}
          onPress={() => run('take', () => post('/api/graph/snapshots', {name}), `Kept “${name.trim()}”`).then(() => setName(''))}>Take a snapshot</Button>
      </div>
      {res.data && !res.data.length && <p className={muted}>No snapshots yet.</p>}
      {(res.data || []).map(sn => (
        <div key={sn.id} className={style({display: 'flex', gap: 12, alignItems: 'center', font: 'body-sm', flexWrap: 'wrap'})}>
          <span className={style({flexGrow: 1})}>
            <b>{sn.name}</b> <span className={muted}>· {ago(sn.created)} · {plural(sn.entities, 'name')}, {plural(sn.relations, 'connection')}, {plural(sn.evidence, 'line')} · {fmtSize(sn.bytes)}</span>
          </span>
          <ActionButton size="S" isDisabled={!!busy} onPress={() => {
            if (window.confirm(`Go back to “${sn.name}”? The graph as it is now is kept as a snapshot first, so you can come back.`)) {
              void run(`revert${sn.id}`, () => post(`/api/graph/snapshots/${sn.id}/revert`, {keep: true}), `The graph is as “${sn.name}” had it`);
            }
          }}><Text>Go back to this</Text></ActionButton>
          <ActionButton size="S" isQuiet isDisabled={!!busy} onPress={() => {
            if (window.confirm(`Delete the snapshot “${sn.name}”? The graph itself doesn’t change.`)) {
              void run(`del${sn.id}`, () => del(`/api/graph/snapshots/${sn.id}`), 'Deleted');
            }
          }}><Text>Delete</Text></ActionButton>
        </div>
      ))}
    </section>
  );
}

function HistoryTab({onChanged}: {onChanged: () => void}) {
  let merges = useApi<{id: number; kept: number; kept_name: string | null; gone_name: string; gone_type: string; rule: string; created: number; undone: number | null}[]>('/api/graph/merges');
  let bans = useApi<{key: string; name: string; created: number}[]>('/api/graph/bans');
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 24, paddingTop: 16})}>
      <Snapshots onChanged={onChanged} />
      <section className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
        <h3 className={sectionLabel}>Merged</h3>
        {merges.data && !merges.data.length && <p className={muted}>Nothing merged yet.</p>}
        {(merges.data || []).map(m => (
          <div key={m.id} className={style({display: 'flex', gap: 12, alignItems: 'center', font: 'body-sm'})}>
            <span className={style({flexGrow: 1})}>“{m.gone_name}” into “{m.kept_name || '?'}” <span className={muted}>· {m.rule} · {ago(m.created)}</span></span>
            {m.undone ? <span className={muted}>undone</span> : (
              <ActionButton size="S" onPress={async () => {
                try {
                  await post(`/api/graph/merges/${m.id}/undo`);
                  merges.reload();
                  onChanged();
                } catch (e: any) {
                  ToastQueue.negative(e.message);
                }
              }}><Text>Undo</Text></ActionButton>
            )}
          </div>
        ))}
      </section>
      <section className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
        <h3 className={sectionLabel}>Removed (not picked out again)</h3>
        {bans.data && !bans.data.length && <p className={muted}>Nothing removed.</p>}
        {(bans.data || []).map(b => (
          <div key={b.key} className={style({display: 'flex', gap: 12, alignItems: 'center', font: 'body-sm'})}>
            <span className={style({flexGrow: 1})}>{b.name}</span>
            <ActionButton size="S" onPress={async () => {
              try {
                await del(`/api/graph/bans?key=${encodeURIComponent(b.key)}`);
                bans.reload();
                onChanged();
              } catch (e: any) {
                ToastQueue.negative(e.message);
              }
            }}><Text>Pick it out again</Text></ActionButton>
          </div>
        ))}
      </section>
    </div>
  );
}

const muted = style({font: 'body-xs', color: 'neutral-subdued', margin: 0});
const sectionLabel = style({font: 'detail-sm', color: 'neutral-subdued', margin: 0});
const card = style({display: 'flex', flexDirection: 'column', gap: 8, padding: 16, borderRadius: 'lg', backgroundColor: 'layer-1'});
const chip = style({font: 'ui-xs', paddingX: 4, borderRadius: 'sm', backgroundColor: 'gray-100', color: 'neutral', cursor: 'default'});
const groupTitle = style({font: 'ui', fontWeight: 'bold', color: 'neutral', textAlign: 'start', backgroundColor: 'transparent', borderWidth: 0, padding: 0, cursor: 'pointer'});

export default GraphPage;
