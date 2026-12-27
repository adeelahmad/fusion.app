// The panels beside the transcript: the summary (TL;DR and key points you can jump to), the speakers (how
// sure each name is, who else it may be), what's mentioned, recordings like this one, notes, the files next
// to it, and its IIIF manifest.
import {useMemo, useState} from 'react';
import type {ReactNode} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Link} from '@react-spectrum/s2/Link';
import {download} from '../../download';
import {Meter} from '@react-spectrum/s2/Meter';
import {Text} from '@react-spectrum/s2/Text';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {Disclosure, DisclosureTitle, DisclosurePanel} from '@react-spectrum/s2/Disclosure';
import {AIButton} from '@react-spectrum/ai';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Copy from '@react-spectrum/s2/icons/Copy';
import Delete from '@react-spectrum/s2/icons/Delete';
import Download from '@react-spectrum/s2/icons/Download';
import Edit from '@react-spectrum/s2/icons/Edit';
import Play from '@react-spectrum/s2/icons/Play';
import Refresh from '@react-spectrum/s2/icons/Refresh';
import {HighlightList} from './Highlights';
import {del, patch, post, useApi, Doc, FileDoc} from '../../api';
import {ago, clock, date, duration, plural, size, title as cap} from '../../format';
import {navigate} from '../../router';
import {useJob} from '../../jobs';
import {usePalette} from '../../theme';
import {JobProgress} from '../../components/bits';
import {Markdown} from '../../components/Markdown';
import type {Analysis} from './Insights';
import {certainty, Matches} from './Reading';
import {NeedsAI} from '../../components/SetUpAI';

const sectionLabel = style({font: 'detail-sm', color: 'neutral-subdued', margin: 0});
const muted = style({font: 'body-sm', color: 'neutral-subdued', margin: 0});
const card = style({display: 'flex', flexDirection: 'column', gap: 8, padding: 12, borderRadius: 'lg', backgroundColor: 'layer-1'});

function TimeButton({t, onSeek}: {t: number; onSeek: (t: number) => void}) {
  return (
    <button type="button" onClick={() => onSeek(t)} className={timeChip} aria-label={`Play from ${clock(t)}`}>{clock(t)}</button>
  );
}
const timeChip = style({
  font: 'ui-xs',
  color: 'neutral',
  backgroundColor: 'gray-100',
  borderWidth: 0,
  borderRadius: 'sm',
  paddingX: 8,
  paddingY: 2,
  cursor: 'pointer',
  flexShrink: 0,
  alignSelf: 'start'
});

const STAMP = /\[(?:#\d+\s*@\s*)?((?:\d{1,2}:)?\d{1,2}:\d{2})(?:\.\d+)?\]|\(((?:\d{1,2}:)?\d{1,2}:\d{2})\)|\b((?:\d{1,2}:)?\d{1,2}:\d{2})\b/;
const CITES = /\s*\[(?:#\d+\s*@\s*)?(?:\d{1,2}:)?\d{1,2}:\d{2}(?:\.\d+)?\]/g;

function stampSeconds(s: string) {
  return s.split(':').reduce((a, n) => a * 60 + Number(n), 0);
}

/** "## Overview" -> TL;DR, "## Key points" etc. -> bullets with their times. */
export function parseSummary(md: string) {
  let sections: {title: string; body: string}[] = [];
  let cur = {title: '', body: ''};
  for (let line of md.split('\n')) {
    let h = line.match(/^#{1,3}\s+(.*)$/);
    if (h) {
      if (cur.title || cur.body.trim()) {
        sections.push(cur);
      }
      cur = {title: h[1].trim(), body: ''};
    } else {
      cur.body += line + '\n';
    }
  }
  if (cur.title || cur.body.trim()) {
    sections.push(cur);
  }
  let tldr = sections.find(s => /overview|tl;?dr|summary/i.test(s.title)) || sections.find(s => !s.title);
  let lists = sections.filter(s => s !== tldr && s.title).map(s => ({
    title: s.title,
    items: s.body.split('\n').map(l => l.match(/^\s*(?:[-*+]|\d+[.)])\s+(.*)$/)?.[1]).filter((x): x is string => !!x).map(text => {
      let m = text.match(STAMP);
      let clean = text.replace(/\*\*/g, '');
      return m ? {t: stampSeconds(m[1] || m[2] || m[3]), text: clean.replace(CITES, '').replace(m[0], '').replace(/^[\s:–—-]+/, '').trim()} : {t: null as number | null, text: clean};
    })
  })).filter(s => s.items.length);
  return {tldr: (tldr?.body || '').replace(CITES, '').trim(), lists};
}

export function SummaryPanel({doc, onSeek, onChanged, aiReady}: {doc: FileDoc; onSeek: (t: number) => void; onChanged: () => void; aiReady: boolean}) {
  let latest = doc.ai_docs.find(d => d.workflow === 'summary');
  let full = useApi<Doc>(latest ? `/api/docs/${latest.id}` : null);
  let job = useJob(() => onChanged());
  let parsed = useMemo(() => (full.data ? parseSummary(full.data.content) : null), [full.data]);
  let run = () => job.start(() => post('/api/ai/run', {file_id: doc.media.id, workflow: 'summary'}));
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      <div className={style({display: 'flex', alignItems: 'center', gap: 8})}>
        <span className={style({font: 'ui-sm', color: 'neutral-subdued', flexGrow: 1})}>
          {latest ? <>Summary · {latest.model || 'AI'} · {ago(latest.created)}</> : 'No summary yet'}
        </span>
        {latest
          ? <ActionButton size="S" isQuiet isDisabled={!aiReady || job.running} onPress={run}><Refresh /><Text>Regenerate</Text></ActionButton>
          : <AIButton isDisabled={!aiReady || job.running} onPress={run}>Summarize</AIButton>}
      </div>
      <JobProgress job={job} title="Summarizing" onCancel={job.cancel} />
      {!aiReady && !latest && <NeedsAI>Summarizing recordings needs AI.</NeedsAI>}
      {parsed && (
        <>
          {parsed.tldr && (
            <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
              <h3 className={sectionLabel}>TL;DR</h3>
              <p className={style({font: 'body-lg', fontFamily: 'serif', margin: 0})}>{parsed.tldr.replace(/\*\*/g, '')}</p>
            </div>
          )}
          {parsed.lists.map(l => (
            <div key={l.title} className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
              <h3 className={sectionLabel}>{l.title}</h3>
              <ul className={style({margin: 0, paddingStart: 16, display: 'flex', flexDirection: 'column', gap: 8})}>
                {l.items.map((it, i) => (
                  <li key={i} className={style({font: 'body-sm'})}>
                    <div className={style({display: 'flex', gap: 8, justifyContent: 'space-between'})}>
                      <span>{it.text}</span>
                      {it.t != null && <TimeButton t={it.t} onSeek={onSeek} />}
                    </div>
                  </li>
                ))}
              </ul>
            </div>
          ))}
          {!parsed.tldr && !parsed.lists.length && full.data && <Markdown text={full.data.content} />}
        </>
      )}
    </div>
  );
}

export function SpeakersPanel({doc, slots, matches, onSeek, onChanged}: {doc: FileDoc; slots: Map<string, number>; matches: Matches | null; onSeek: (t: number) => void; onChanged: () => void}) {
  let pal = usePalette();
  let [names, setNames] = useState<Record<number, string>>({});
  let total = doc.speakers.reduce((n, s) => n + (s.seconds || 0), 0) || 1;
  let name = async (ids: number[], to: string) => {
    try {
      await post('/api/speakers/name', {ids, name: to});
      ToastQueue.positive(`Named ${to}`, {timeout: 3000});
      onChanged();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
      {[...doc.speakers].sort((a, b) => (b.seconds || 0) - (a.seconds || 0)).map(s => {
        let first = doc.turns.find(t => t.label === s.label);
        let m = matches?.speakers[s.label] || null;
        let sure = certainty(s.voice || null, m, matches?.threshold ?? 0.6);
        let label = s.voice || s.label;
        return (
          <div key={s.id} className={card}>
            <div className={style({display: 'flex', alignItems: 'center', gap: 8})}>
              <span aria-hidden style={{background: pal.slot(slots.get(s.label) ?? 99), width: 12, height: 12, borderRadius: 3}} />
              <span className={style({font: 'title', flexGrow: 1, minWidth: 0, overflow: 'hidden', textOverflow: 'ellipsis'})}>{label}</span>
              {first && <ActionButton size="S" isQuiet aria-label={`Hear ${label}`} onPress={() => onSeek(first!.t0)}><Play /></ActionButton>}
            </div>
            <Meter label={`${s.label} · ${plural(s.turns, 'turn')}`} value={Math.round(((s.seconds || 0) / total) * 100)}
              valueLabel={`${clock(s.seconds)} · ${Math.round(((s.seconds || 0) / total) * 100)}%`} size="S" styles={style({width: 'full'})} />
            {m && !s.auto && (
              <span className={muted}>
                {m.score != null ? `Sounds ${m.score.toFixed(2)} like ${label}` : 'Not matched to a named voice'}
                {sure ? ' · unsure' : ''}
              </span>
            )}
            {!!m?.alternatives.filter(a => a.score >= 0.3).length && (
              <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
                {m.alternatives.filter(a => a.score >= 0.3).map(a => (
                  <ActionButton key={a.name} size="S" onPress={() => name([s.id], a.name)}>
                    <Text>{`It's ${a.name} · ${a.score.toFixed(2)}`}</Text>
                  </ActionButton>
                ))}
              </div>
            )}
            <form className={style({display: 'flex', gap: 8, alignItems: 'end'})} onSubmit={e => {
              e.preventDefault();
              if ((names[s.id] || '').trim()) {
                name([s.id], names[s.id].trim());
              }
            }}>
              <TextField aria-label="Who is it?" placeholder="Who is it?" size="S" styles={style({flexGrow: 1})}
                value={names[s.id] ?? ''} onChange={v => setNames({...names, [s.id]: v})} />
              <Button size="S" variant="secondary" type="submit" isDisabled={!(names[s.id] || '').trim()}>Name</Button>
            </form>
            <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
              {s.voice && <Link href={`/people/${encodeURIComponent(s.voice)}`}>{s.voice}'s page</Link>}
              {s.voice && (
                <Link onPress={async () => {
                  try {
                    await post('/api/speakers/unname', {ids: [s.id]});
                    ToastQueue.positive(`No longer ${s.voice}`, {timeout: 3000});
                    onChanged();
                  } catch (e: any) {
                    ToastQueue.negative(e.message);
                  }
                }}>Not {s.voice}</Link>
              )}
            </div>
          </div>
        );
      })}
      {!doc.speakers.length && <p className={muted}>No speakers were told apart in this recording.</p>}
    </div>
  );
}

export function EntitiesPanel({analysis, onFind}: {analysis: Analysis | null; onFind: (text: string) => void}) {
  if (!analysis) {
    return <p className={muted}>Reading the lines…</p>;
  }
  let groups = analysis.mentioned.filter(g => g.items.length);
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      {groups.map(g => (
        <div key={g.kind} className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
          <h3 className={sectionLabel}>{g.emoji} {g.label}</h3>
          <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
            {g.items.map(it => (
              <ActionButton key={it.text} size="S" onPress={() => onFind(it.text)}>
                <Text>{it.text}{it.count > 1 ? ` · ${it.count}` : ''}</Text>
              </ActionButton>
            ))}
          </div>
        </div>
      ))}
      {!groups.length && <p className={muted}>No names, places, amounts or dates found in the lines.</p>}
      {(analysis.emotions.length > 0 || analysis.sounds.length > 0) && (
        <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
          <h3 className={sectionLabel}>Moods and sounds</h3>
          <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap', font: 'body-sm'})}>
            {[...analysis.emotions.map(e => `${e.emoji} ${cap(e.emotion)} · ${e.lines}`), ...analysis.sounds.map(e => `${e.emoji} ${cap(e.event)} · ${e.lines}`)].map(x => (
              <span key={x} className={style({paddingX: 8, paddingY: 2, borderRadius: 'full', backgroundColor: 'gray-100'})}>{x}</span>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}

interface SimilarRow {
  id: number;
  name: string;
  title: string | null;
  dated: number | null;
  duration: number | null;
  language: string | null;
  score: number;
  people: string[];
  words: string[];
  same_folder: boolean;
}

export function SimilarPanel({fileId}: {fileId: number}) {
  let res = useApi<SimilarRow[]>(`/api/files/${fileId}/similar`);
  if (res.error) {
    return <p className={muted}>{(res.error as any)?.message || String(res.error)}</p>;
  }
  if (!res.data) {
    return <p className={muted}>Looking…</p>;
  }
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      {res.data.map(r => (
        <div key={r.id} className={card}>
          <Link href={`/file/${r.id}`}>{r.title || r.name.replace(/\.[^.]+$/, '')}</Link>
          <span className={muted}>{[date(r.dated), duration(r.duration), r.language].filter(Boolean).join(' · ')}</span>
          <span className={style({font: 'body-sm'})}>
            {[r.people.length ? `${r.people.join(', ')} speak in both` : '', r.words.length ? `both mention ${r.words.join(', ')}` : '',
              r.same_folder ? 'same folder' : ''].filter(Boolean).join('; ')}
          </span>
        </div>
      ))}
      {!res.data.length && <p className={muted}>Nothing alike yet: no shared people or distinctive words.</p>}
    </div>
  );
}

export function NotesPanel({doc, onSeek, onChanged, onNote, onOpenHighlight}: {doc: FileDoc; onSeek: (t: number) => void; onChanged: () => void; onNote: (idx: number) => void; onOpenHighlight: (id: number) => void}) {
  let [text, setText] = useState<string>(doc.media.notes || '');
  let [editing, setEditing] = useState<number | null>(null);
  let [edit, setEdit] = useState('');
  let dirty = (doc.media.notes || '') !== text;
  let lineNotes = (doc.notes || []).filter((n: any) => n.idx != null && n.highlight_id == null);
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
        <TextArea label="Notes on the recording" value={text} onChange={setText} styles={style({width: 'full'})} />
        <div>
          <Button size="S" variant="secondary" isDisabled={!dirty} onPress={async () => {
            try {
              await patch(`/api/files/${doc.media.id}/meta`, {notes: text});
              ToastQueue.positive('Notes saved', {timeout: 2500});
              onChanged();
            } catch (e: any) {
              ToastQueue.negative(e.message);
            }
          }}>Save</Button>
        </div>
      </div>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
        <h3 className={sectionLabel}>Highlights</h3>
        <HighlightList hs={doc.highlights || []} onOpen={onOpenHighlight} onSeek={onSeek} />
      </div>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
        <h3 className={sectionLabel}>On lines</h3>
        {lineNotes.map((n: any) => (
          <div key={n.id} className={card}>
            <div className={style({display: 'flex', gap: 8, alignItems: 'start'})}>
              {n.t != null && <TimeButton t={n.t} onSeek={onSeek} />}
              {editing === n.id ? (
                <TextField aria-label="Note" value={edit} onChange={setEdit} size="S" styles={style({flexGrow: 1})} autoFocus />
              ) : <span className={style({font: 'body-sm', flexGrow: 1})}>{n.text}</span>}
              {editing === n.id ? (
                <Button size="S" variant="secondary" onPress={async () => {
                  try {
                    await patch(`/api/notes/${n.id}`, {text: edit});
                    setEditing(null);
                    onChanged();
                  } catch (e: any) {
                    ToastQueue.negative(e.message);
                  }
                }}>Save</Button>
              ) : <ActionButton size="S" isQuiet aria-label="Edit the note" onPress={() => {
                setEditing(n.id);
                setEdit(n.text);
              }}><Edit /></ActionButton>}
              <ActionButton size="S" isQuiet aria-label="Delete the note" onPress={async () => {
                try {
                  await del(`/api/notes/${n.id}`);
                  onChanged();
                } catch (e: any) {
                  ToastQueue.negative(e.message);
                }
              }}><Delete /></ActionButton>
            </div>
            {n.line && <span className={muted}>“{n.line}”</span>}
          </div>
        ))}
        {!lineNotes.length && <p className={muted}>None yet: use ✎ on a line in Edit mode, or pick a line below.</p>}
        {doc.segments.length > 0 && (
          <div>
            <ActionButton size="S" onPress={() => onNote(doc.segments[0].idx)}><Text>Note on the first line…</Text></ActionButton>
          </div>
        )}
      </div>
    </div>
  );
}

const EXPORT_FILES: [string, string][] = [['txt', 'Text'], ['dialog', 'Text with speakers'], ['srt', 'Subtitles (SRT)'], ['vtt', 'Subtitles (WebVTT)'],
  ['md', 'Markdown'], ['pdf', 'PDF'], ['json', 'JSON (everything)'], ['iiif', 'IIIF manifest'], ['wav', 'Audio as WAV'], ['audio', 'The original file']];

export function FilesPanel({doc}: {doc: FileDoc}) {
  let outputs = doc.media.outputs;
  let list: string[] = Array.isArray(outputs) ? outputs : outputs && typeof outputs === 'object' ? Object.values(outputs).flat() as string[] : [];
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
        <h3 className={sectionLabel}>The recording</h3>
        <code className={style({font: 'code-sm', overflowWrap: 'anywhere'})}>{doc.media.path}</code>
        <span className={muted}>{[size(doc.media.size), doc.media.ext].filter(Boolean).join(' · ')}</span>
      </div>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
        <h3 className={sectionLabel}>Written next to it</h3>
        {list.map(p => <code key={String(p)} className={style({font: 'code-xs', overflowWrap: 'anywhere'})}>{String(p)}</code>)}
        {!list.length && <p className={muted}>None written (or not recorded).</p>}
      </div>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
        <h3 className={sectionLabel}>Download</h3>
        <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
          {EXPORT_FILES.map(([k, label]) => (
            <Button key={k} size="S" variant="secondary" onPress={() => download(`/api/files/${doc.media.id}/export?format=${k}`)}>
              <Download /><Text>{label}</Text>
            </Button>
          ))}
        </div>
      </div>
    </div>
  );
}

export function IIIFPanel({fileId, published, onAccess}: {fileId: number; published: string | null; onAccess: () => void}) {
  let man = useApi<any>(`/api/files/${fileId}/iiif`);
  let here = `${window.location.origin}/api/files/${fileId}/iiif`;
  let copy = async (text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      ToastQueue.info('Copied', {timeout: 2000});
    } catch {
      ToastQueue.negative('Copying was blocked: select the address and copy it');
    }
  };
  let m = man.data;
  let pages = m?.items?.[0]?.annotations?.length || 0;
  let lines = (m?.items?.[0]?.annotations || []).reduce((n: number, p: any) => n + (p.items?.length || 0), 0);
  let ranges = (m?.structures || []).reduce((n: number, r: any) => n + (r.items?.length || 0), 0);
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
      <Row label="For you (signed in)" value={here} onCopy={copy} />
      {published
        ? <Row label="Published (anyone, no sign-in)" value={published} onCopy={copy} />
        : <p className={muted}>Not published. <Link onPress={onAccess}>Change who sees it</Link> to give IIIF viewers an address that needs no sign-in.</p>}
      <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
        <Button size="S" variant="secondary" onPress={() => download(`/api/files/${fileId}/iiif?download=1`)}><Download /><Text>Download manifest</Text></Button>
      </div>
      {m && (
        <span className={muted}>IIIF Presentation 3 · {plural(pages, 'annotation page')} with {plural(lines, 'annotation')} · {plural(ranges, 'range')} (chapters, speakers) · {plural((m.metadata || []).length, 'metadata pair')}</span>
      )}
      {m && (
        <Disclosure isQuiet>
          <DisclosureTitle>The manifest</DisclosureTitle>
          <DisclosurePanel>
            <pre className={style({font: 'code-xs', overflow: 'auto', maxHeight: 420, margin: 0, whiteSpace: 'pre-wrap'})}>{JSON.stringify(m, null, 1)}</pre>
          </DisclosurePanel>
        </Disclosure>
      )}
    </div>
  );
}

function Row({label, value, onCopy}: {label: string; value: string; onCopy: (v: string) => void}): ReactNode {
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
      <span className={sectionLabel}>{label}</span>
      <div className={style({display: 'flex', gap: 8, alignItems: 'center'})}>
        <code className={style({font: 'code-xs', overflowWrap: 'anywhere', flexGrow: 1})}>{value}</code>
        <ActionButton size="S" isQuiet aria-label="Copy" onPress={() => onCopy(value)}><Copy /></ActionButton>
      </div>
    </div>
  );
}

export function goPerson(name: string) {
  navigate(`/people/${encodeURIComponent(name)}`);
}
