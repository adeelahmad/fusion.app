// One node of the graph in full, beside the map: a person (a voice) - who they talk with, what they mention, what
// others say about them; a name, place, date... - where it's said and by whom (each line playable), its
// connections, its DBpedia resource, your notes; and what you can do to it: rename, retype, say it's one of the
// voices, merge it into another, connect it, remove it (it isn't picked out again).
import {useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Link} from '@react-spectrum/s2/Link';
import {Menu, MenuItem, MenuTrigger} from '@react-spectrum/s2/Menu';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {ProgressCircle} from '@react-spectrum/s2/ProgressCircle';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {LinkEditor, LinkFacts} from '../../fields/fields';
import More from '@react-spectrum/s2/icons/More';
import Close from '@react-spectrum/s2/icons/Close';
import {del, get, patch, post, useApi} from '../../api';
import {NotYet} from '../../found/NotYet';
import {MentionArea} from '../../mention/MentionArea';
import {clock, date as fmtDate, duration as fmtDuration} from '../../format';
import {ShapeIcon, TYPES, TYPE_LABEL, useTypeColor} from '../../components/GraphView';

interface Item {id: number; idx: number; a: number | null; b: number | null; t: number | null; quote: string; said_by: string | null; origin: string; how: string; line: string | null}
interface EntityDetail {
  entity: Record<string, any>;
  aliases: {alias: string; origin: string}[];
  relations: {id: number; type: string; description: string | null; origin: string; hidden: number; src: number; dst: number; other: number;
    other_name: string; other_type: string; other_voice: number | null; n: number; two_way?: boolean; outgoing?: boolean; seen_as?: string | null;
    valid_from?: string | null; valid_to?: string | null; confidence?: number | null}[];
  files: {media_id: number; name: string; dated: number | null; items: Item[]}[];
  said_by: {name: string; voice_id: number | null; n: number}[];
  mentions: number;
  recordings: number;
  group: {id: number; title: string} | null;
}
type NodeInfo = ({kind: 'entity'} & EntityDetail)
  | {kind: 'voice'; voice: {id: number; name: string; named: boolean; recordings: number; seconds: number | null}; talks_with: {voice_id: number | null; name: string; n: number}[]; mentions: {id: number; name: string; type: string; voice_id: number | null; n: number}[]; person: EntityDetail | null}
  | {kind: 'speaker'; label: string; recording: {id: number; name: string; title: string | null; dated: number | null}; mentions: {id: number; name: string; type: string; n: number}[]}
  | {kind: 'recording'; recording: {id: number; name: string; title: string | null; dated: number | null; duration: number | null}; graph: Record<string, any> | null};

const HOW: Record<string, string> = {
  'recorded on': 'the recording’s date', 'recorded at': 'where it was recorded', about: 'what it’s about',
  creator: 'made it', contributor: 'took part', dated: 'a date of yours', family: 'family', mention: '', together: ''
};

export function NodePanel({id, onSelect, onChanged}: {id: string; onSelect: (id: string) => void; onChanged: () => void}) {
  let res = useApi<NodeInfo>(`/api/graph/node/${encodeURIComponent(id)}`);
  let info = res.data;
  if (res.error) {
    return <p className={muted}>{String(res.error.message || res.error)}</p>;
  }
  if (!info) {
    return <ProgressCircle aria-label="Loading" isIndeterminate size="S" />;
  }
  let changed = () => {
    res.reload();
    onChanged();
  };
  if (info.kind === 'entity') {
    return <EntityPanel e={info} onSelect={onSelect} onChanged={changed} />;
  }
  if (info.kind === 'voice') {
    let v = info.voice;
    return (
      <div className={panel}>
        <div>
          <h2 className={title}>{v.name}</h2>
          <p className={muted}>{v.named ? 'A person' : 'A voice not named yet'} · {v.recordings} recording{v.recordings === 1 ? '' : 's'}
            {v.seconds ? ` · ${fmtDuration(v.seconds)} talking` : ''}</p>
          <Link href={`/people/${encodeURIComponent(v.name)}`}>{v.named ? `${v.name}’s page` : 'Name this voice'}</Link>
        </div>
        {info.talks_with.length > 0 && (
          <Section label="Talks with">
            <div className={chips}>
              {info.talks_with.map(t => (
                <button key={`${t.voice_id}-${t.name}`} type="button" className={chip} disabled={!t.voice_id}
                  onClick={() => t.voice_id && onSelect(`v${t.voice_id}`)}>{t.name} <span className={count}>{t.n}</span></button>
              ))}
            </div>
          </Section>
        )}
        {info.mentions.length > 0 && (
          <Section label="Mentions">
            <MentionList items={info.mentions} onSelect={onSelect} />
          </Section>
        )}
        {info.person && <EntityPanel e={info.person} onSelect={onSelect} onChanged={changed} asPerson />}
      </div>
    );
  }
  if (info.kind === 'speaker') {
    let r = info.recording;
    return (
      <div className={panel}>
        <h2 className={title}>{info.label}</h2>
        <p className={muted}>A speaker no voice was found for, in <Link href={`/file/${r.id}`}>{r.title || r.name}</Link></p>
        {info.mentions.length > 0 && <Section label="Mentions"><MentionList items={info.mentions} onSelect={onSelect} /></Section>}
      </div>
    );
  }
  let r = info.recording;
  return (
    <div className={panel}>
      <h2 className={title}>{r.title || r.name}</h2>
      <p className={muted}>{r.dated ? fmtDate(r.dated) : ''}{r.duration ? ` · ${fmtDuration(r.duration)}` : ''}
        {info.graph?.refined ? ' · refined with AI' : ''}</p>
      <Link href={`/file/${r.id}`}>Open the recording</Link>
    </div>
  );
}

function MentionList({items, onSelect}: {items: {id: number; name: string; type: string; voice_id?: number | null; n: number}[]; onSelect: (id: string) => void}) {
  let color = useTypeColor();
  return (
    <div className={chips}>
      {items.map(m => (
        <button key={m.id} type="button" className={chip} onClick={() => onSelect(m.voice_id ? `v${m.voice_id}` : `e${m.id}`)}>
          <ShapeIcon type={m.type} color={color(m.type)} size={10} /> {m.name} <span className={count}>{m.n}</span>
        </button>
      ))}
    </div>
  );
}

function Section({label, children}: {label: string; children: React.ReactNode}) {
  return (
    <section className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      <h3 className={sectionLabel}>{label}</h3>
      {children}
    </section>
  );
}

async function act(fn: () => Promise<unknown>, done: () => void, ok?: string) {
  try {
    await fn();
    if (ok) {
      ToastQueue.positive(ok, {timeout: 2500});
    }
    done();
  } catch (e: any) {
    ToastQueue.negative(e.message);
  }
}

function EntityPanel({e, onSelect, onChanged, asPerson}: {e: EntityDetail; onSelect: (id: string) => void; onChanged: () => void; asPerson?: boolean}) {
  let x = e.entity;
  let color = useTypeColor();
  let [notes, setNotes] = useState<string>(x.notes || '');
  let [dialog, setDialog] = useState<null | 'rename' | 'merge' | 'voice' | 'connect'>(null);
  useEffect(() => setNotes(x.notes || ''), [x.id, x.notes]);
  let about = useApi<{abstract?: string; thumbnail?: string}>(x.uri ? `/api/graph/dbpedia?uri=${encodeURIComponent(x.uri)}` : null);
  let visible = e.relations.filter(r => !r.hidden);
  let [openRel, setOpenRel] = useState<number | null>(null);
  return (
    <div className={panel}>
      {!asPerson && (
        <div className={style({display: 'flex', gap: 8, alignItems: 'start'})}>
          <div className={style({flexGrow: 1, minWidth: 0})}>
            <h2 className={title}>{x.name}</h2>
            <p className={style({font: 'ui-sm', color: 'neutral-subdued', margin: 0, display: 'flex', gap: 4, alignItems: 'center'})}>
              <ShapeIcon type={x.type} color={color(x.type)} /> {(TYPE_LABEL[x.type] || x.type).replace(/s$/, '').replace(/ie$/, 'y')}
              {x.value ? ` · ${x.value}` : ''} · said {e.mentions}× in {e.recordings} recording{e.recordings === 1 ? '' : 's'}
            </p>
          </div>
          <MenuTrigger>
            <ActionButton isQuiet aria-label="What to do with it"><More /></ActionButton>
            <Menu onAction={k => {
              let key = String(k);
              if (key === 'remove') {
                act(() => del(`/api/graph/entities/${x.id}`), onChanged, `${x.name} removed: it won’t be picked out again`);
              } else if (key === 'hide') {
                act(() => patch(`/api/graph/entities/${x.id}`, {hidden: !x.hidden}), onChanged);
              } else {
                setDialog(key as any);
              }
            }}>
              <MenuItem id="rename"><Text>Rename…</Text></MenuItem>
              <MenuItem id="merge"><Text>It’s the same as…</Text></MenuItem>
              {x.type === 'Person' || x.type === 'Other' ? <MenuItem id="voice"><Text>This person is a voice…</Text></MenuItem> : null}
              <MenuItem id="connect"><Text>Connect to…</Text></MenuItem>
              <MenuItem id="hide"><Text>{x.hidden ? 'Show it again' : 'Hide it'}</Text></MenuItem>
              <MenuItem id="remove"><Text>Remove (don’t pick it out again)</Text></MenuItem>
            </Menu>
          </MenuTrigger>
        </div>
      )}
      {!asPerson && <NotYet entity={x} onDone={onChanged} />}
      {!asPerson && (
        <Picker label="Type" size="S" selectedKey={x.type} onSelectionChange={k => k && k !== x.type &&
          act(() => patch(`/api/graph/entities/${x.id}`, {type: String(k)}), onChanged)} styles={style({width: 200})}>
          {TYPES.map(t => <PickerItem key={t} id={t}>{(TYPE_LABEL[t] || t).replace(/s$/, '').replace(/ie$/, 'y')}</PickerItem>)}
        </Picker>
      )}
      {x.uri && (
        <div className={card}>
          <div className={style({display: 'flex', gap: 12})}>
            {about.data?.thumbnail && <img src={about.data.thumbnail} alt="" className={style({width: 56, height: 56, borderRadius: 'default', objectFit: 'cover'})} />}
            <div className={style({minWidth: 0})}>
              <Link href={x.uri} target="_blank" rel="noreferrer">{decodeURIComponent(x.uri.split('/').pop() || x.uri).replace(/_/g, ' ')} on DBpedia</Link>
              {x.wikidata && <span className={muted}> · Wikidata {x.wikidata}</span>}
              <p className={style({font: 'body-xs', margin: 0, marginTop: 4})}>{about.data?.abstract?.slice(0, 320) || x.description || ''}</p>
            </div>
          </div>
          <div>
            <ActionButton size="XS" isQuiet onPress={() => act(() => patch(`/api/graph/entities/${x.id}`, {uri: null}), onChanged, 'Unlinked')}>
              <Text>Not this one</Text>
            </ActionButton>
          </div>
        </div>
      )}
      {!x.uri && x.description && <p className={style({font: 'body-sm', margin: 0})}>{x.description}</p>}
      {e.aliases.length > 0 && (
        <p className={muted}>Also: {e.aliases.map(a => a.alias).join(', ')}</p>
      )}
      {e.said_by.length > 0 && (
        <Section label="Said by">
          <div className={chips}>
            {e.said_by.map(s => (
              <button key={`${s.voice_id}-${s.name}`} type="button" className={chip} disabled={!s.voice_id}
                onClick={() => s.voice_id && onSelect(`v${s.voice_id}`)}>{s.name} <span className={count}>{s.n}</span></button>
            ))}
          </div>
        </Section>
      )}
      {visible.length > 0 && (
        <Section label="Connections">
          <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
            {visible.slice(0, 40).map(r => (
              <div key={r.id} className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
                <div className={style({display: 'flex', gap: 8, alignItems: 'center', font: 'body-sm', flexWrap: 'wrap'})}>
                  <button type="button" className={style({font: 'body-sm', color: 'neutral-subdued', backgroundColor: 'transparent', borderWidth: 0, padding: 0, cursor: 'pointer', textDecoration: 'underline', textDecorationStyle: 'dotted'})}
                    title="When it held, how sure, and its fields" aria-expanded={openRel === r.id} onClick={() => setOpenRel(openRel === r.id ? null : r.id)}>
                    {r.two_way ? `↔ ${r.type}` : r.src === x.id ? r.type : r.seen_as || `← ${r.type}`}
                  </button>
                  <button type="button" className={linkish} onClick={() => onSelect(r.other_voice ? `v${r.other_voice}` : `e${r.other}`)}>{r.other_name}</button>
                  {r.n > 1 && <span className={count}>{r.n}×</span>}
                  {r.origin === 'llm' && <span className={count} title="found by AI">AI</span>}
                  <LinkFacts r={r} />
                  <ActionButton size="XS" isQuiet aria-label={`Remove the connection to ${r.other_name}`}
                    onPress={() => act(() => del(`/api/graph/relations/${r.id}`), onChanged)}><Close /></ActionButton>
                </div>
                {openRel === r.id && (
                  <LinkEditor r={{...r, outgoing: r.outgoing ?? r.src === x.id}} from={x.name} onChanged={onChanged} onClose={() => setOpenRel(null)} />
                )}
              </div>
            ))}
          </div>
        </Section>
      )}
      {e.files.length > 0 && (
        <Section label="Where it’s said">
          <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
            {e.files.slice(0, 30).map(f => (
              <div key={f.media_id} className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
                <div className={style({font: 'ui-sm', fontWeight: 'bold'})}>
                  <Link href={`/file/${f.media_id}`} isQuiet>{f.name}</Link>
                  {f.dated && <span className={muted}> · {fmtDate(f.dated)}</span>}
                </div>
                {f.items.slice(0, 8).map(it => it.idx < 0 ? (
                  <p key={it.id} className={muted}>{it.quote}{HOW[it.how] ? ` (${HOW[it.how]})` : ''}</p>
                ) : (
                  <div key={it.id} className={style({display: 'flex', gap: 8, alignItems: 'start'})}>
                    <Link href={`/file/${f.media_id}?t=${Math.floor(it.t || 0)}`} isQuiet>{clock(it.t || 0)}</Link>
                    <span className={style({font: 'body-xs'})}>
                      {it.said_by && <b>{it.said_by}: </b>}
                      <Quote line={it.line || it.quote} a={it.a} b={it.b} />
                      {it.origin === 'llm' && <span className={count}> AI</span>}
                    </span>
                  </div>
                ))}
              </div>
            ))}
          </div>
        </Section>
      )}
      <Section label="Your notes">
        <MentionArea aria-label="Notes" value={notes} onChange={setNotes} />
        <div>
          <Button size="S" variant="secondary" isDisabled={notes === (x.notes || '')}
            onPress={() => act(() => patch(`/api/graph/entities/${x.id}`, {notes}), onChanged, 'Notes saved')}>Save notes</Button>
        </div>
      </Section>
      <DialogTrigger isOpen={dialog === 'rename'} onOpenChange={o => !o && setDialog(null)}>
        <span hidden />
        <RenameDialog name={x.name} onSave={name => act(() => patch(`/api/graph/entities/${x.id}`, {name}), onChanged)} />
      </DialogTrigger>
      <DialogTrigger isOpen={dialog === 'merge' || dialog === 'connect'} onOpenChange={o => !o && setDialog(null)}>
        <span hidden />
        <PickDialog title={dialog === 'merge' ? `${x.name} is the same as…` : `Connect ${x.name} to…`} exclude={x.id}
          withType={dialog === 'connect'}
          onPick={(other, type) => dialog === 'merge'
            ? act(() => post('/api/graph/merge', {keep: other, ids: [x.id]}), () => {
              onChanged();
              onSelect(`e${other}`);
            }, 'Merged')
            : act(() => post('/api/graph/relations', {src: x.id, dst: other, type}), onChanged, 'Connected')} />
      </DialogTrigger>
      <DialogTrigger isOpen={dialog === 'voice'} onOpenChange={o => !o && setDialog(null)}>
        <span hidden />
        <VoiceDialog name={x.name} onPick={voice => act(() => patch(`/api/graph/entities/${x.id}`, {voice}), onChanged, `${x.name} is ${voice}`)} />
      </DialogTrigger>
    </div>
  );
}

function Quote({line, a, b}: {line: string; a: number | null; b: number | null}) {
  if (a == null || b == null || b > line.length) {
    return <>{line}</>;
  }
  return <>{line.slice(0, a)}<mark className={style({backgroundColor: 'notice-subtle', color: 'neutral', borderRadius: 'sm'})}>{line.slice(a, b)}</mark>{line.slice(b)}</>;
}

function RenameDialog({name, onSave}: {name: string; onSave: (name: string) => void}) {
  let [v, setV] = useState(name);
  return (
    <Dialog size="S">
      {({close}) => (
        <>
          <Heading slot="title">Rename</Heading>
          <Content>
            <TextField label="Name" value={v} onChange={setV} autoFocus styles={style({width: 'full'})} />
            <p className={muted}>The old name stays as another name for it.</p>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isDisabled={!v.trim() || v === name} onPress={() => {
              onSave(v.trim());
              close();
            }}>Rename</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

function PickDialog({title: heading, exclude, withType, onPick}: {title: string; exclude: number; withType?: boolean; onPick: (id: number, type: string) => void}) {
  let [q, setQ] = useState('');
  let [type, setType] = useState('');
  let [hits, setHits] = useState<{id: number; name: string; type: string; mentions: number}[]>([]);
  let [picked, setPicked] = useState<number | null>(null);
  useEffect(() => {
    if (q.trim().length < 2) {
      setHits([]);
      return;
    }
    let live = true;
    get<{id: number; name: string; type: string; mentions: number}[]>(`/api/graph/search?q=${encodeURIComponent(q)}`)
      .then(r => live && setHits(r.filter(h => h.id !== exclude))).catch(() => {});
    return () => {
      live = false;
    };
  }, [q, exclude]);
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">{heading}</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
              <SearchField label="Find it" value={q} onChange={setQ} autoFocus />
              <div role="listbox" aria-label="Found" className={style({display: 'flex', flexDirection: 'column', gap: 4, maxHeight: 240, overflow: 'auto'})}>
                {hits.map(h => (
                  <button key={h.id} type="button" role="option" aria-selected={picked === h.id} className={pick({isOn: picked === h.id})}
                    onClick={() => setPicked(h.id)}>{h.name} <span className={count}>{h.type} · {h.mentions}</span></button>
                ))}
              </div>
              {withType && <TextField label="How they’re connected" placeholder="works at, is the sister of…" value={type} onChange={setType} />}
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isDisabled={picked == null || (withType && !type.trim())} onPress={() => {
              onPick(picked!, type.trim());
              close();
            }}>{withType ? 'Connect' : 'Merge'}</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

function VoiceDialog({name, onPick}: {name: string; onPick: (voice: string) => void}) {
  let voices = useApi<{name: string; auto?: number}[]>('/api/voices');
  let [v, setV] = useState<string | null>(null);
  return (
    <Dialog size="S">
      {({close}) => (
        <>
          <Heading slot="title">{name} is…</Heading>
          <Content>
            <Picker label="A voice" selectedKey={v} onSelectionChange={k => setV(k ? String(k) : null)} styles={style({width: 'full'})}>
              {(Array.isArray(voices.data) ? voices.data : (voices.data as any)?.voices || []).map((x: any) => (
                <PickerItem key={x.name} id={x.name}>{x.name}</PickerItem>
              ))}
            </Picker>
            <p className={muted}>What’s said about {name} then connects to that voice.</p>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isDisabled={!v} onPress={() => {
              onPick(v!);
              close();
            }}>Link</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

const panel = style({display: 'flex', flexDirection: 'column', gap: 16, minWidth: 0});
const title = style({font: 'heading-sm', margin: 0, overflowWrap: 'anywhere'});
const muted = style({font: 'body-xs', color: 'neutral-subdued', margin: 0});
const sectionLabel = style({font: 'detail-sm', color: 'neutral-subdued', margin: 0});
const chips = style({display: 'flex', flexWrap: 'wrap', gap: 4});
const chip = style({
  display: 'flex',
  alignItems: 'center',
  gap: 4,
  font: 'ui-sm',
  color: 'neutral',
  backgroundColor: 'gray-100',
  borderWidth: 0,
  borderRadius: 'full',
  paddingX: 8,
  paddingY: 2,
  cursor: 'pointer'
});
const count = style({font: 'ui-xs', color: 'neutral-subdued'});
const card = style({display: 'flex', flexDirection: 'column', gap: 4, padding: 12, borderRadius: 'lg', backgroundColor: 'layer-2'});
const linkish = style({
  font: 'body-sm',
  color: 'accent',
  backgroundColor: 'transparent',
  borderWidth: 0,
  padding: 0,
  cursor: 'pointer',
  textAlign: 'start'
});
const pick = style({
  font: 'ui',
  textAlign: 'start',
  color: 'neutral',
  backgroundColor: {default: 'transparent', isOn: 'gray-200'},
  borderWidth: 0,
  borderRadius: 'default',
  padding: 8,
  cursor: 'pointer'
});
