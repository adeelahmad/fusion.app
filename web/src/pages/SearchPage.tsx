// Search: every transcript line, with facets, sorting, batch actions, words and saving a search as a
// collection. The URL holds the whole search, so it can be bookmarked and shared. Pictures that show the words come
// first (PictureSearch), then moments that sound like them (SoundSearch).
import {useEffect, useMemo, useState} from 'react';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Header, Heading as SectionHeading, Picker, PickerItem, PickerSection} from '@react-spectrum/s2/Picker';
import {Pager, perPage, rememberPer} from '../components/Pager';
import {Accordion, AccordionItem, AccordionItemTitle, AccordionItemPanel} from '@react-spectrum/s2/Accordion';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {Button} from '@react-spectrum/s2/Button';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {ToggleButton} from '@react-spectrum/s2/ToggleButton';
import {Text} from '@react-spectrum/s2/Text';
import {DateRangePicker} from '@react-spectrum/s2/DateRangePicker';
import {Dialog, DialogContainer, DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Content} from '@react-spectrum/s2/Content';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {TextField} from '@react-spectrum/s2/TextField';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {Form} from '@react-spectrum/s2/Form';
import {TagGroup, Tag} from '@react-spectrum/s2/TagGroup';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {ContextualHelp, Heading as HelpHeading, Content as HelpContent} from '@react-spectrum/s2/ContextualHelp';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {parseDate} from '@internationalized/date';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import CollectionIcon from '@react-spectrum/s2/icons/Collection';
import TextIcon from '@react-spectrum/s2/icons/Text';
import {get, post, qs, SearchResponse, useApi, logActivity} from '../api';
import {hours, plural, title as cap} from '../format';
import {findHref} from '../search/model';
import {navigate, setParams, useLocation} from '../router';
import {collectionsChanged} from '../App';
import {RecordingsTable} from '../components/RecordingsTable';
import {PartialNotice} from '../components/TranscribeRest';
import {ErrorNote, Page, PageHeader, Section} from '../components/Page';
import {WordCloud} from '../components/WordCloud';
import {CLASS_LABEL, classOf} from '../components/ClassBadge';
import {PictureSearch} from '../components/PictureSearch';
import {SoundSearch} from '../components/SoundSearch';
import {FileSearch, TypePicker} from '../components/FileSearch';
import {MeaningSearch} from '../components/MeaningSearch';
import {LinePicks} from '../components/RecordingsTable';
import {Added, addPicks, CheckWordsDialog, Pick} from '../datasets/PickedPassages';
import {buildSimilaritySet} from '../datasets/similarity';
import {buildQa} from '../datasets/buildqa';
import CompareIcon from '@react-spectrum/s2/icons/Compare';
import QaIcon from '@react-spectrum/s2/icons/HelpCircle';

// every order, grouped by what it goes by (a column's header sorts by it too, either way)
const SORT_GROUPS: [string, [string, string][]][] = [
  ['Recorded', [['newest', 'Newest'], ['oldest', 'Oldest']]],
  ['The file', [['modified', 'Modified, newest first'], ['modified_asc', 'Modified, oldest first'],
    ['created', 'Created, newest first'], ['created_asc', 'Created, oldest first'],
    ['size', 'Largest files'], ['size_asc', 'Smallest files'], ['name', 'Name, A to Z'], ['name_desc', 'Name, Z to A'],
    ['title', 'Title, A to Z'], ['title_desc', 'Title, Z to A'], ['type', 'File type, A to Z'], ['type_desc', 'File type, Z to A'],
    ['folder', 'Folder, A to Z'], ['folder_desc', 'Folder, Z to A']]],
  ['In Fusion', [['added', 'Added to the library, newest first'], ['added_asc', 'Added to the library, oldest first'],
    ['updated', 'Recently transcribed'], ['updated_asc', 'Transcribed longest ago'],
    ['edited', 'Recently edited'], ['edited_asc', 'Edited longest ago']]],
  ['What it holds', [['longest', 'Longest'], ['shortest', 'Shortest'], ['speakers', 'Most speakers'], ['speakers_asc', 'Fewest speakers'],
    ['language', 'Language, A to Z'], ['language_desc', 'Language, Z to A']]],
  ['How it\'s used', [['viewed', 'Most viewed'], ['viewed_asc', 'Least viewed'], ['recently_viewed', 'Recently viewed']]]
];

// Search shows completed recordings unless Status says otherwise: f.kind=any in the address is "every status"
const ANY_KIND = 'any';
const DEFAULT_KINDS = ['ok'];

/** The statuses the search is for: those chosen, else completed only (none with f.kind=any). */
function kindsOf(params: URLSearchParams) {
  return params.has('f.kind') ? params.getAll('f.kind').filter(v => v !== ANY_KIND) : DEFAULT_KINDS;
}

/** The address's search, as the API takes it (the default status filled in, "any" left out; how many a page holds:
 * the last you chose when the address doesn't say). */
function apiParams(params: URLSearchParams) {
  let p = new URLSearchParams(params);
  p.delete('type');
  let kinds = kindsOf(params);
  p.delete('f.kind');
  kinds.forEach(k => p.append('f.kind', k));
  let per = perPage(params, 20);
  if (per !== 20) {
    p.set('per', String(per));
  }
  return p;
}

function searchParams(params: URLSearchParams) {
  let out: Record<string, string[]> = {};
  apiParams(params).forEach((v, k) => {
    if (k === 'q' || k.startsWith('f.') || ['from', 'to', 'min', 'max', 'sort', 'page', 'per', 'exact'].includes(k)) {
      (out[k] ||= []).push(v);
    }
  });
  return out;
}

/** Search: recordings (their transcripts) by default; another type (email, documents...) searches those files. */
export default function SearchPage() {
  let {params} = useLocation();
  let type = params.get('type') || 'recordings';
  return type === 'recordings' ? <RecordingSearch /> : type === 'everything' ? <MeaningSearch /> : <FileSearch type={type} />;
}

function RecordingSearch() {
  let {params, search} = useLocation();
  let q = params.get('q') || '';
  let [text, setText] = useState(q);
  let [words, setWords] = useState(false);
  let [complete, setComplete] = useState<{word: string; words: string[]}>({word: '', words: []});
  useEffect(() => setText(q), [q]);
  let all = useMemo(() => searchParams(params), [search]);
  let apiSearch = useMemo(() => {
    let p = apiParams(params).toString();
    return p ? `?${p}` : '';
  }, [search]);
  let res = useApi<SearchResponse>(`/api/search${apiSearch}`);
  // lines ticked in the matches, for the speech dataset (kept as the search changes, so lines of several searches add up)
  let [picks, setPicks] = useState<Map<string, Pick>>(new Map());
  let lines: LinePicks = useMemo(() => ({
    has: (m, i) => picks.has(`${m}-${i}`),
    toggle: (r, i, t0, on) => setPicks(cur => {
      let next = new Map(cur);
      if (on) {
        next.set(`${r.id}-${i}`, {media_id: r.id, idx: i, name: r.title || r.name, t0});
      } else {
        next.delete(`${r.id}-${i}`);
      }
      return next;
    })
  }), [picks]);
  let data = res.data;
  let page = data?.page || 1;
  let per = data?.per_page || 20;
  let sort = params.get('sort') || (q ? 'relevance' : 'newest');
  let kinds = kindsOf(params);
  let setKinds = (list: string[]) => setParams({'f.kind': list.length ? list : [ANY_KIND], page: null});
  // the filters as tags: the statuses searched for (completed, unless you chose), then the rest
  let filters: [string, string][] = [...kinds.map(k => ['f.kind', k] as [string, string]),
    ...[...params.entries()].filter(([k]) => k.startsWith('f.') && k !== 'f.kind')];
  let everything = useMemo(() => {
    let query = {...all};
    delete query.page;
    delete query.per;
    return {query};
  }, [all]);

  let sonic = !!data?.sonic;
  let exact = params.get('exact') === '1';
  // words in the transcripts that begin like the one being typed (Sonic), to pick instead of typing on
  useEffect(() => {
    let last = /([^\s()"!|&:<>=-][^\s()"!|&:<>=]*)$/.exec(text)?.[1] || '';
    if (!sonic || text === q || last.length < 2) {
      setComplete({word: '', words: []});
      return;
    }
    let stop = false;
    let t = setTimeout(async () => {
      try {
        let r = await get(`/api/search/suggest?q=${encodeURIComponent(text)}`);
        if (!stop) {
          setComplete({word: r.word || '', words: (r.words || []).filter((w: string) => w !== last.toLowerCase())});
        }
      } catch {
        // (no suggestions is fine)
      }
    }, 180);
    return () => {
      stop = true;
      clearTimeout(t);
    };
  }, [text, q, sonic]);
  let submit = (v: string) => {
    setComplete({word: '', words: []});
    setParams({q: v.trim() || null, page: null, sort: params.get('sort') === 'relevance' && !v.trim() ? null : params.get('sort')}, {replace: false});
    if (v.trim()) {
      logActivity('search', undefined, {q: v.trim()});
    }
  };

  let facets = data ? Object.entries(data.facets).filter(([, f]) => f.values.length > 0) : [];
  let wordQuery = qs({...Object.fromEntries(Object.entries(everything.query).map(([k, v]) => [k, v])), top: 60});

  return (
    <Page width="full">
      <PageHeader
        title="Recordings"
        description={data ? `${plural(data.total, 'recording')}${q ? ` with “${q}”` : ''}${filters.length > (params.has('f.kind') ? 0 : 1) ? ', filtered' : ''}${params.has('f.kind') ? '' : ' (completed: remove the filter for every status)'}` : 'Every word of every transcript'}
        actions={<>
          <ToggleButton isSelected={words} onChange={setWords}><TextIcon /><Text>Words</Text></ToggleButton>
          <SaveSearch query={everything.query} disabled={!data?.total} />
          <ActionButton isDisabled={!data?.total} onPress={() => {
            let p = new URLSearchParams(apiParams(params));
            p.set('scope', 'search');
            ['page', 'per', 'sort'].forEach(k => p.delete(k));
            navigate(`/duplicates?${p}`);
          }}><Text>Find duplicates</Text></ActionButton>
          <ActionButton onPress={() => navigate(findHref(q, {tab: 'all'}))}><Text>Every kind of file</Text></ActionButton>
          <ActionButton onPress={() => navigate(`/resources${q ? `?q=${encodeURIComponent(q)}` : ''}`)}><Text>In files and what nodes found</Text></ActionButton>
        </>} />
      <section className="fu-section" data-attn="high" aria-label="Search">
      <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'})}>
        <SearchField
          aria-label="Search transcripts"
          placeholder="budget (london OR paris) -draft speaker:John year:2024"
          value={text}
          onChange={setText}
          onSubmit={submit}
          onClear={() => setParams({q: null, page: null})}
          size="L"
          styles={style({flexGrow: 1, minWidth: 240})} />
        <SearchHelp />
        <TypePicker value="recordings" />
        {sonic && (
          <ToggleButton isSelected={!exact} onChange={on => setParams({exact: on ? null : '1', page: null})}>
            <Text>Similar spellings</Text>
          </ToggleButton>
        )}
        <Picker label="Sort" labelPosition="side" value={sort} onChange={k => setParams({sort: String(k), page: null})} styles={style({width: 260})}>
          {q ? <PickerItem key="relevance" id="relevance">Best match</PickerItem> : null}
          {SORT_GROUPS.map(([group, sorts]) => (
            <PickerSection key={group} id={group}>
              <Header><SectionHeading>{group}</SectionHeading></Header>
              {sorts.map(([k, label]) => <PickerItem key={k} id={k}>{label}</PickerItem>)}
            </PickerSection>
          ))}
        </Picker>
        <DateRangePicker
          label="Dated"
          labelPosition="side"
          value={params.get('from') && params.get('to') ? {start: parseDate(params.get('from')!), end: parseDate(params.get('to')!)} : null}
          onChange={v => setParams({from: v ? v.start.toString() : null, to: v ? v.end.toString() : null, page: null})} />
      </div>
      {complete.words.length > 0 && (
        <div className={style({display: 'flex', gap: 4, alignItems: 'center', flexWrap: 'wrap', font: 'ui-sm', color: 'neutral-subdued'})}>
          <span>Words like {complete.word}:</span>
          {complete.words.map(w => (
            <ActionButton key={w} size="S" isQuiet onPress={() => submit(text.slice(0, text.length - complete.word.length) + w)}>{w}</ActionButton>
          ))}
        </div>
      )}
      {!!q && !!data?.variants?.length && (
        <span className={style({font: 'ui-sm', color: 'neutral-subdued'})}>
          Also found spelled {data.variants.slice(0, 12).join(', ')}{data.variants.length > 12 ? '…' : ''} (similar spellings{exact ? '' : ': turn off to find only the words as written'}).
        </span>
      )}
      {filters.length > 0 && (
        <TagGroup
          label="Filters"
          labelPosition="side"
          items={filters.map(([k, v]) => ({id: `${k}=${v}`, k, v}))}
          onRemove={keys => {
            let gone = new Set([...keys].map(String));
            let next: Record<string, string[] | null> = {page: null};
            for (let [k] of filters) {
              next[k] = k === 'f.kind' ? kinds.filter(v => !gone.has(`${k}=${v}`)) : params.getAll(k).filter(v => !gone.has(`${k}=${v}`));
            }
            if (next['f.kind'] && !next['f.kind'].length) {
              next['f.kind'] = [ANY_KIND];  // every status, not the default again
            }
            setParams(next);
          }}
          renderEmptyState={() => null}>
          {t => <Tag id={t.id} textValue={`${t.k.slice(2)}: ${t.v}`}>{`${data?.facets[t.k.slice(2)]?.label || cap(t.k.slice(2))}: ${t.k === 'f.kind' ? KINDS[t.v] || t.v : data?.facets[t.k.slice(2)]?.values.find(x => x.value === t.v)?.label || t.v}`}</Tag>}
        </TagGroup>
      )}
      {data?.warning && (
        <InlineAlert variant="notice">
          <Heading>Read differently</Heading>
          <Content>{cap(data.warning)}.</Content>
        </InlineAlert>
      )}
      </section>
      <ErrorNote error={res.error} onRetry={res.reload} />
      <PictureSearch q={q} />
      <SoundSearch q={q} />
      {words && (
        <Section title="The most frequent words here" description="Pick one to add it to the search.">
          <WordCloud source={`/api/words${wordQuery}`} onWord={w => setParams({q: (q ? q + ' ' : '') + w, page: null}, {replace: false})} />
        </Section>
      )}
      <div className="fu-searchgrid" data-facets={facets.length > 0 || undefined}>
        {facets.length > 0 && (
          <aside aria-label="Filters" className="fu-section fu-facets" data-attn="medium">
            <h2 className="fu-h3">Filters</h2>
            <Accordion allowsMultipleExpanded defaultExpandedKeys={['ns', 'voice', 'language', 'year', 'collection', 'kind']} density="compact" isQuiet>
              {facets.map(([key, f]) => (
                <AccordionItem key={key} id={key}>
                  <AccordionItemTitle>{f.label}</AccordionItemTitle>
                  <AccordionItemPanel>
                    <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
                      {f.multi && <span className={style({font: 'body-2xs', color: 'neutral-subdued'})}>Recordings with all you pick</span>}
                      {f.values.slice(0, 40).map(v => (
                        <Checkbox
                          key={v.value}
                          size="S"
                          isSelected={v.selected}
                          onChange={on => {
                            if (key === 'kind') {
                              setKinds(on ? [...kinds, v.value] : kinds.filter(x => x !== v.value));
                              return;
                            }
                            let cur = params.getAll(`f.${key}`);
                            setParams({[`f.${key}`]: on ? [...cur, v.value] : cur.filter(x => x !== v.value), page: null});
                          }}>
                          <span className={style({display: 'flex', gap: 8, justifyContent: 'space-between', width: 'full'})}>
                            <span className={style({display: 'inline-flex', alignItems: 'center', gap: 8})}>
                              {key === 'class' && <span className="fu-classbar" data-class={v.value} style={{alignSelf: 'center', height: 12}} aria-hidden />}
                              {v.label || facetLabel(key, v.value)}{v.auto ? ' (unnamed)' : ''}
                            </span>
                            <span className={style({color: 'neutral-subdued', font: 'ui-sm'})}>{v.count.toLocaleString()}</span>
                          </span>
                        </Checkbox>
                      ))}
                    </div>
                  </AccordionItemPanel>
                </AccordionItem>
              ))}
            </Accordion>
          </aside>
        )}
        <section className="fu-section" data-attn="medium" data-flush aria-label="Results">
          {!q && <PartialNotice />}
          {!!q && <PickBar picks={picks} rows={data?.results || []} setPicks={setPicks} />}
          <RecordingsTable
            lines={q ? lines : undefined}
            label="Recordings"
            rows={data?.results || []}
            loading={res.loading}
            total={data?.total || 0}
            sort={sort}
            onSort={s => setParams({sort: s, page: null})}
            everything={everything}
            showMatches={!!q}
            query={q}
            onChanged={res.reload}
            extraActions={target => [{
              label: 'Build similarity set',
              icon: <CompareIcon />,
              onPress: () => {
                if (!('ids' in target)) {
                  ToastQueue.info('Pick up to 60 recordings on the page to build a similarity set from.', {timeout: 6000});
                  return;
                }
                buildSimilaritySet({resources: target.ids.slice(0, 60).map(id => `m${id}`)});
              }
            }, {
              label: 'Build Q&A',
              icon: <QaIcon />,
              onPress: () => {
                if (!('ids' in target)) {
                  ToastQueue.info('Pick the recordings on the page to build questions and answers from.', {timeout: 6000});
                  return;
                }
                buildQa(target.ids.slice(0, 500).map(id => `m${id}`));
              }
            }]}
            emptyTitle={q ? 'No recordings say that' : 'No recordings yet'}
            emptyText={q ? 'Try fewer words, another spelling (theek, thik), or remove a filter.' : 'Transcribe some with Fusion, or add a watched folder.'} />
          {data && (
            <Pager page={page} per={per} total={data.total}
              note={`${hours(data.results.reduce((a, r) => a + (r.duration || 0), 0))} on this page`}
              onPage={n => {
                setParams({page: n > 1 ? String(n) : null}, {replace: false});
                window.scrollTo({top: 0});
              }}
              onPer={n => {
                rememberPer(n);
                setParams({per: String(n), page: null});
              }} />
          )}
        </section>
      </div>
    </Page>
  );
}

/** Above the results while searching: tick lines, then add them to the speech dataset (Datasets › Fine-tune ›
 * Speech) as clips with their words, checked in the dialog; or build a similarity set from them (the passages nearest
 * to each, judged on Same or not? › Passages). */
function PickBar({picks, rows, setPicks}: {picks: Map<string, Pick>; rows: SearchResponse['results']; setPicks: (m: Map<string, Pick>) => void}) {
  let shown = rows.flatMap(r => (r.snippets || []).map(s => ({media_id: r.id, idx: s.idx, name: r.title || r.name, t0: s.t0})));
  let allShown = shown.length > 0 && shown.every(p => picks.has(`${p.media_id}-${p.idx}`));
  let [busy, setBusy] = useState(false);
  let [added, setAdded] = useState<Added | null>(null);
  let [building, setBuilding] = useState(false);
  let similar = async () => {
    setBuilding(true);
    try {
      if (await buildSimilaritySet({lines: [...picks.values()].map(p => ({media_id: p.media_id, idx: p.idx}))})) {
        setPicks(new Map());
      }
    } finally {
      setBuilding(false);
    }
  };
  let add = async () => {
    setBusy(true);
    try {
      setAdded(await addPicks([...picks.values()]));
      setPicks(new Map());
    } catch (e: any) {
      ToastQueue.negative(e.message, {timeout: 8000});
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className={style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap', paddingX: 12, paddingY: 8})}>
      <span className={style({font: 'ui-sm', color: 'neutral-subdued'})}>
        {picks.size ? `${plural(picks.size, 'line')} picked` : 'Tick lines to teach whisper their words, or to find passages like them'}
      </span>
      <ActionButton size="S" isDisabled={!shown.length} onPress={() => {
        let next = new Map(picks);
        shown.forEach(p => allShown ? next.delete(`${p.media_id}-${p.idx}`) : next.set(`${p.media_id}-${p.idx}`, p));
        setPicks(next);
      }}><Text>{allShown ? 'Untick the lines shown' : 'Tick every line shown'}</Text></ActionButton>
      <Button variant="accent" size="S" isDisabled={!picks.size} isPending={busy} onPress={add}><Text>Add to speech dataset</Text></Button>
      <Button variant="secondary" size="S" isDisabled={!picks.size} isPending={building} onPress={similar}><Text>Build similarity set</Text></Button>
      <DialogContainer onDismiss={() => setAdded(null)}>
        {added && <CheckWordsDialog res={added} />}
      </DialogContainer>
      {picks.size > 0 && <ActionButton size="S" isQuiet onPress={() => setPicks(new Map())}><Text>Clear</Text></ActionButton>}
    </div>
  );
}

const KINDS: Record<string, string> = {ok: 'Completed', 'in progress': 'In progress (queued or transcribing)', failed: 'Failed',
  voices: 'Voices only (no known voice yet)', 'no speech': 'No speech', english: 'English, left for later', deferred: 'Waiting',
  skipped: 'Skipped', background: 'Music or noise only', unprocessed: 'Not transcribed yet', invalid: 'Invalid source file'};

function facetLabel(key: string, v: string) {
  if (key === 'kind') {
    return KINDS[v] || v;
  }
  if (key === 'class') {
    return CLASS_LABEL[classOf(v)];
  }
  if (key === 'views') {
    return v.charAt(0).toUpperCase() + v.slice(1);
  }
  if (key === 'language') {
    return ({'roman-urdu': 'Roman Urdu', english: 'English', urdu: 'Urdu', mixed: 'Mixed'} as Record<string, string>)[v] || v;
  }
  return v;
}

function SaveSearch({query, disabled}: {query: Record<string, string[]>; disabled: boolean}) {
  let [name, setName] = useState('');
  let [description, setDescription] = useState('');
  let [busy, setBusy] = useState(false);
  return (
    <DialogTrigger>
      <Button variant="secondary" isDisabled={disabled}><CollectionIcon /><Text>Save as collection</Text></Button>
      <Dialog size="M">
        {({close}) => (
          <>
            <Heading slot="title">Save this search as a collection</Heading>
            <Content>
              <p className={style({font: 'body', marginTop: 0})}>
                The collection keeps the search as its rules, so new recordings that match join it by themselves.
                You can change the rules, add or leave out recordings by hand later.
              </p>
              <Form onSubmit={e => e.preventDefault()}>
                <TextField label="Name" value={name} onChange={setName} isRequired autoFocus />
                <TextArea label="What it's for (optional)" value={description} onChange={setDescription} />
              </Form>
            </Content>
            <ButtonGroup>
              <Button variant="secondary" onPress={close}>Cancel</Button>
              <Button variant="accent" isPending={busy} isDisabled={!name.trim()} onPress={async () => {
                setBusy(true);
                try {
                  let r = await post('/api/collections', {name: name.trim(), description, from_search: query});
                  collectionsChanged();
                  close();
                  ToastQueue.positive(`Saved ${r.name}: ${plural(r.members, 'recording')}` + (r.skipped?.length ? ` (left out: ${r.skipped.join(', ')})` : ''), {timeout: 6000});
                  navigate(`/collections/${r.id}`);
                } catch (e: any) {
                  ToastQueue.negative(e.message);
                } finally {
                  setBusy(false);
                }
              }}>Save</Button>
            </ButtonGroup>
          </>
        )}
      </Dialog>
    </DialogTrigger>
  );
}

const EXAMPLES: [string, string][] = [
  ['budget london', 'both words, anywhere in a recording: lines, translation, title, notes, your fields, AI notes'],
  ['"twelve thousand"', 'the exact phrase'],
  ['budget OR invoice', 'either (also |)'],
  ['budget -draft', 'leave out (also NOT, !)'],
  ['budget (kitchen OR bathroom)', 'group with brackets'],
  ['speaker:John said:budget', 'who is in it; what was said in its lines'],
  ['GMT20240305-meeting.m4a', 'a file name, or a piece of its path, as typed (those come first)'],
  ['name:zoom path:/Volumes/NAS/Calls', 'only in file names, or in full paths'],
  ['title:launch notes:card folder:2024', 'your title, notes, a folder'],
  ['lang:english status:failed in:Launch', 'language, status, a collection'],
  ['year:2024 after:2024-03 before:2024-06', 'when it was recorded'],
  ['duration>10m size<50MB words>500 speakers>=3', 'compare numbers'],
  ['is:edited has:notes is:video', 'yes/no facts'],
  ['is:partial', 'transcribed in part (voice rules left parts out)'],
  ['venue:London budget>1000', 'your own fields'],
];

function SearchHelp() {
  return (
    <ContextualHelp variant="help" placement="bottom end">
      <HelpHeading>Searching</HelpHeading>
      <HelpContent>
        <div className={style({display: 'grid', gridTemplateColumns: 'auto 1fr', columnGap: 12, rowGap: 8, font: 'body-sm'})}>
          {EXAMPLES.map(([q, what]) => (
            <div key={q} style={{display: 'contents'}}>
              <code className={style({font: 'code-sm', color: 'heading'})}>{q}</code>
              <span>{what}</span>
            </div>
          ))}
        </div>
        <p className={style({font: 'body-sm', marginTop: 12, marginBottom: 0})}>
          AND, OR and NOT work in any case where they sit between words. Words match their beginnings: budg finds budget.
        </p>
      </HelpContent>
    </ContextualHelp>
  );
}
