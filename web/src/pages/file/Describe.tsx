// The archival description: what IIIF viewers show (titles and summaries per language, date, languages, people,
// subjects, rights, attribution, provider, identifiers, links, label/value pairs, Dublin Core terms) and who may
// see it (private, restricted, public, and which parts a public recording opens).
import {useEffect, useMemo, useState} from 'react';
import type {ReactNode} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Radio, RadioGroup} from '@react-spectrum/s2/RadioGroup';
import {TagGroup, Tag} from '@react-spectrum/s2/TagGroup';
import {Text} from '@react-spectrum/s2/Text';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Add from '@react-spectrum/s2/icons/Add';
import Delete from '@react-spectrum/s2/icons/Delete';
import {patch, useApi, FileDoc} from '../../api';
import {plural} from '../../format';
import type {Analysis} from './Insights';

interface Description {
  label?: Record<string, string>;
  summary?: Record<string, string>;
  navDate?: string;
  languages?: string[];
  people?: {name: string; role: 'creator' | 'contributor'; voice?: string}[];
  subjects?: string[];
  rights?: string;
  requiredStatement?: {label: string; value: string};
  provider?: {label: string; homepage: string; logo: string};
  homepage?: string;
  identifiers?: string[];
  related?: {label: string; url: string}[];
  pairs?: {label: string; value: string}[];
  dcterms?: {term: string; value: string}[];
  open?: {media: boolean; text: boolean; index: boolean};
}
interface Answer {
  description: Description;
  access: 'private' | 'restricted' | 'public';
  rights: [string, string][];
  dcterms: string[];
  published: string | null;
  title: string | null;
  summary: string | null;
  language: string | null;
}

const head = style({font: 'title-sm', margin: 0});
const hint = style({font: 'body-xs', color: 'neutral-subdued', margin: 0});
const group = style({display: 'flex', flexDirection: 'column', gap: 8, paddingY: 12, borderWidth: 0, borderBottomWidth: 1, borderStyle: 'solid', borderColor: 'gray-200'});
const LANGS: Record<string, string> = {english: 'en', urdu: 'ur', 'roman-urdu': 'ur-Latn', mixed: 'ur-Latn'};

function Part({title, tech, help, children}: {title: string; tech?: string; help?: string; children: ReactNode}) {
  return (
    <section className={group}>
      <div className={style({display: 'flex', alignItems: 'baseline', gap: 8, flexWrap: 'wrap'})}>
        <h3 className={head}>{title}</h3>
        {tech && <span className={style({font: 'code-xs', color: 'neutral-subdued'})}>{tech}</span>}
      </div>
      {help && <p className={hint}>{help}</p>}
      {children}
    </section>
  );
}

function Rows<T>({items, onChange, blank, render, addLabel}: {items: T[]; onChange: (v: T[]) => void; blank: T; render: (it: T, set: (v: T) => void) => ReactNode; addLabel: string}) {
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      {items.map((it, i) => (
        <div key={i} className={style({display: 'flex', gap: 8, alignItems: 'end'})}>
          {render(it, v => onChange(items.map((x, j) => (j === i ? v : x))))}
          <ActionButton isQuiet size="S" aria-label="Remove" onPress={() => onChange(items.filter((_, j) => j !== i))}><Delete /></ActionButton>
        </div>
      ))}
      <div><ActionButton size="S" onPress={() => onChange([...items, blank])}><Add /><Text>{addLabel}</Text></ActionButton></div>
    </div>
  );
}

export function Describe({doc, analysis, tldr, onSaved}: {doc: FileDoc; analysis: Analysis | null; tldr: string; onSaved: () => void}) {
  let res = useApi<Answer>(`/api/files/${doc.media.id}/description`);
  let [d, setD] = useState<Description | null>(null);
  let [access, setAccess] = useState<Answer['access']>('private');
  let [title, setTitle] = useState('');
  let [summary, setSummary] = useState('');
  let [subject, setSubject] = useState('');
  let [lang, setLang] = useState('');
  let [saving, setSaving] = useState(false);
  useEffect(() => {
    if (res.data) {
      setD(res.data.description);
      setAccess(res.data.access);
      setTitle(res.data.title || '');
      setSummary(res.data.summary || '');
    }
  }, [res.data]);
  let people = useMemo(() => [...new Set(doc.speakers.map(s => s.voice).filter((v): v is string => !!v && !v.startsWith('Unknown ')))], [doc.speakers]);
  let suggestions = useMemo(() => {
    let got = new Set((d?.subjects || []).map(s => s.toLowerCase()));
    return (analysis?.mentioned || []).filter(g => ['place', 'person', 'occasion', 'family'].includes(g.kind))
      .flatMap(g => g.items.map(i => i.text)).filter(t => !got.has(t.toLowerCase())).slice(0, 12);
  }, [analysis, d?.subjects]);
  if (res.error) {
    return <p className={hint}>{(res.error as any)?.message || String(res.error)}</p>;
  }
  if (!d || !res.data) {
    return <p className={hint}>Loading…</p>;
  }
  let set = (k: keyof Description, v: any) => setD({...d, [k]: v});
  let extraLangs = Object.keys({...(d.label || {}), ...(d.summary || {})}).filter(k => k !== 'none');
  let detected = LANGS[(res.data.language || '').toLowerCase()];
  let save = async () => {
    setSaving(true);
    try {
      if (title !== (res.data!.title || '') || summary !== (res.data!.summary || '')) {
        await patch(`/api/files/${doc.media.id}/meta`, {title, description: summary});
      }
      await patch(`/api/files/${doc.media.id}/description`, {...d, access});
      ToastQueue.positive('Description saved', {timeout: 2500});
      res.reload();
      onSaved();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setSaving(false);
    }
  };
  return (
    <div className={style({display: 'flex', flexDirection: 'column'})}>
      <div className={style({display: 'flex', alignItems: 'center', gap: 8, paddingBottom: 8})}>
        <span className={style({font: 'ui-sm', flexGrow: 1, color: 'neutral-subdued'})}>
          {access === 'public' ? 'Published as IIIF' : access === 'restricted' ? 'Listed, with a lock' : 'Not published'}
        </span>
        <Button variant="accent" size="S" onPress={save} isPending={saving}>Save</Button>
      </div>

      <Part title="Access" tech="who sees it · what IIIF publishes">
        <RadioGroup aria-label="Access" value={access} onChange={v => setAccess(v as Answer['access'])}>
          <Radio value="private">Private: only people signed in to Fusion</Radio>
          <Radio value="restricted">Restricted: listed with a lock, nothing opened</Radio>
          <Radio value="public">Public: anyone with the address, no sign-in</Radio>
        </RadioGroup>
        {access === 'public' && (
          <div className={style({display: 'flex', gap: 16, flexWrap: 'wrap'})}>
            {(['media', 'text', 'index'] as const).map(k => (
              <Checkbox key={k} isSelected={d.open?.[k] ?? true} onChange={v => set('open', {...(d.open || {media: true, text: true, index: true}), [k]: v})}>
                {k === 'media' ? 'The audio or video' : k === 'text' ? 'The words (transcript, captions, notes)' : 'Chapters'}
              </Checkbox>
            ))}
          </div>
        )}
        {res.data.published && <p className={hint}>Published at {res.data.published}</p>}
        <p className={hint}>Fusion answers only on this computer unless you start it for your network (fusion serve --host) or put it behind a web server; set IIIF base address in Settings to the address others use.</p>
      </Part>

      <Part title="Title and summary" tech="label · summary">
        <TextField label="Title" value={title} onChange={setTitle} placeholder={doc.media.name} styles={style({width: 'full'})} />
        <TextArea label="Summary" value={summary} onChange={setSummary} styles={style({width: 'full'})} />
        {!summary && tldr && (
          <div><ActionButton size="S" onPress={() => setSummary(tldr)}><Text>Use the AI summary</Text></ActionButton></div>
        )}
        {extraLangs.map(code => (
          <div key={code} className={style({display: 'flex', flexDirection: 'column', gap: 8, padding: 8, borderRadius: 'lg', backgroundColor: 'layer-1'})}>
            <div className={style({display: 'flex', alignItems: 'center', gap: 8})}>
              <span className={style({font: 'ui', fontWeight: 'bold', flexGrow: 1})}>{code}</span>
              <ActionButton isQuiet size="S" aria-label={`Remove ${code}`} onPress={() => {
                let l = {...(d.label || {})};
                let s = {...(d.summary || {})};
                delete l[code];
                delete s[code];
                setD({...d, label: l, summary: s});
              }}><Delete /></ActionButton>
            </div>
            <TextField label={`Title (${code})`} value={d.label?.[code] || ''} onChange={v => set('label', {...(d.label || {}), [code]: v})} styles={style({width: 'full'})} />
            <TextArea label={`Summary (${code})`} value={d.summary?.[code] || ''} onChange={v => set('summary', {...(d.summary || {}), [code]: v})} styles={style({width: 'full'})} />
          </div>
        ))}
        <div className={style({display: 'flex', gap: 8, alignItems: 'end'})}>
          <TextField label="Another language" placeholder="ur, ar, ur-Latn" value={lang} onChange={setLang} size="S" styles={style({width: 160})} />
          <ActionButton size="S" isDisabled={!/^[a-z]{2,3}(-[A-Za-z0-9]{2,8})*$/.test(lang.trim())} onPress={() => {
            set('label', {...(d.label || {}), [lang.trim()]: d.label?.[lang.trim()] || ''});
            setLang('');
          }}><Add /><Text>Add</Text></ActionButton>
        </div>
      </Part>

      <Part title="Date" tech="navDate" help="Shown in viewers' timelines. Empty: when it was recorded.">
        <TextField aria-label="Date" placeholder="2024-03-02 or 2024-03-02T19:30" value={d.navDate || ''} onChange={v => set('navDate', v)} styles={style({width: 280})} />
      </Part>

      <Part title="Languages" tech="language">
        <TagGroup aria-label="Languages" items={(d.languages || []).map(x => ({id: x}))} onRemove={keys => set('languages', (d.languages || []).filter(x => !keys.has(x)))}
          renderEmptyState={() => <span className={hint}>None given{detected ? `; heard: ${detected}` : ''}</span>}>
          {t => <Tag id={t.id}>{t.id}</Tag>}
        </TagGroup>
        {detected && !(d.languages || []).includes(detected) && (
          <div><ActionButton size="S" onPress={() => set('languages', [...(d.languages || []), detected])}><Add /><Text>{`Add ${detected} (heard)`}</Text></ActionButton></div>
        )}
      </Part>

      <Part title="Creators and contributors" tech="dc:creator · dc:contributor">
        <Rows items={d.people || []} onChange={v => set('people', v)} blank={{name: '', role: 'contributor'}} addLabel="Add person"
          render={(p, upd) => (
            <>
              <TextField aria-label="Name" placeholder="Name" value={p.name} onChange={v => upd({...p, name: v})} size="S" styles={style({flexGrow: 1})} />
              <Picker aria-label="Role" value={p.role} onChange={k => upd({...p, role: k as 'creator' | 'contributor'})} size="S" styles={style({width: 140})}>
                <PickerItem id="creator">Creator</PickerItem>
                <PickerItem id="contributor">Contributor</PickerItem>
              </Picker>
            </>
          )} />
        {people.some(n => !(d.people || []).some(p => p.name === n)) && (
          <div><ActionButton size="S" onPress={() => set('people', [...(d.people || []), ...people.filter(n => !(d.people || []).some(p => p.name === n)).map(n => ({name: n, role: 'contributor' as const, voice: n}))])}>
            <Add /><Text>{`Add who speaks (${plural(people.length, 'person', 'people')})`}</Text>
          </ActionButton></div>
        )}
      </Part>

      <Part title="Subjects" tech="dc:subject · schema:about">
        <TagGroup aria-label="Subjects" items={(d.subjects || []).map(x => ({id: x}))} onRemove={keys => set('subjects', (d.subjects || []).filter(x => !keys.has(x)))}
          renderEmptyState={() => <span className={hint}>None yet</span>}>
          {t => <Tag id={t.id}>{t.id}</Tag>}
        </TagGroup>
        <div className={style({display: 'flex', gap: 8, alignItems: 'end'})}>
          <TextField aria-label="A subject" placeholder="A subject" value={subject} onChange={setSubject} size="S" styles={style({flexGrow: 1})}
            onKeyDown={e => {
              if (e.key === 'Enter' && subject.trim()) {
                set('subjects', [...(d.subjects || []), subject.trim()]);
                setSubject('');
              }
            }} />
          <ActionButton size="S" isDisabled={!subject.trim()} onPress={() => {
            set('subjects', [...(d.subjects || []), subject.trim()]);
            setSubject('');
          }}><Add /><Text>Add</Text></ActionButton>
        </div>
        {suggestions.length > 0 && (
          <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center'})}>
            <span className={hint}>From the lines:</span>
            {suggestions.map(s => <ActionButton key={s} size="S" isQuiet onPress={() => set('subjects', [...(d.subjects || []), s])}><Text>{`+ ${s}`}</Text></ActionButton>)}
          </div>
        )}
      </Part>

      <Part title="Rights" tech="rights" help="A Creative Commons licence or a RightsStatements.org statement.">
        <Picker aria-label="Rights" value={d.rights || 'none'} onChange={k => set('rights', k === 'none' ? '' : String(k))} styles={style({width: 'full'})}>
          {[['none', 'None'], ...res.data.rights].map(([k, label]) => <PickerItem key={k} id={k}>{label}</PickerItem>)}
        </Picker>
      </Part>

      <Part title="Required attribution" tech="requiredStatement" help="Viewers show it next to the player.">
        <div className={style({display: 'flex', gap: 8})}>
          <TextField aria-label="Label" placeholder="Attribution" value={d.requiredStatement?.label || ''} size="S" styles={style({width: 140})}
            onChange={v => set('requiredStatement', {label: v, value: d.requiredStatement?.value || ''})} />
          <TextField aria-label="Statement" placeholder="Courtesy of …" value={d.requiredStatement?.value || ''} size="S" styles={style({flexGrow: 1})}
            onChange={v => set('requiredStatement', {label: d.requiredStatement?.label || 'Attribution', value: v})} />
        </div>
      </Part>

      <Part title="Provider" tech="provider" help="Who holds the recording. Viewers show the name and logo.">
        <TextField label="Name" value={d.provider?.label || ''} size="S" onChange={v => set('provider', {...(d.provider || {label: '', homepage: '', logo: ''}), label: v})} />
        <TextField label="Homepage" placeholder="https://" value={d.provider?.homepage || ''} size="S" onChange={v => set('provider', {...(d.provider || {label: '', homepage: '', logo: ''}), homepage: v})} />
        <TextField label="Logo" placeholder="https://…/logo.png" value={d.provider?.logo || ''} size="S" onChange={v => set('provider', {...(d.provider || {label: '', homepage: '', logo: ''}), logo: v})} />
      </Part>

      <Part title="Related link (homepage)" tech="homepage">
        <TextField aria-label="Homepage" placeholder="https://" value={d.homepage || ''} size="S" onChange={v => set('homepage', v)} styles={style({width: 'full'})} />
      </Part>

      <Part title="Identifiers" tech="dc:identifier" help="A catalogue or accession number.">
        <Rows items={(d.identifiers || []).map(x => ({v: x}))} onChange={v => set('identifiers', v.map(x => x.v))} blank={{v: ''}} addLabel="Add identifier"
          render={(x, upd) => <TextField aria-label="Identifier" value={x.v} onChange={v => upd({v})} size="S" styles={style({flexGrow: 1})} />} />
      </Part>

      <Part title="Other related links" tech="seeAlso">
        <Rows items={d.related || []} onChange={v => set('related', v)} blank={{label: '', url: ''}} addLabel="Add link"
          render={(x, upd) => (
            <>
              <TextField aria-label="Label" placeholder="Label" value={x.label} onChange={v => upd({...x, label: v})} size="S" styles={style({width: 140})} />
              <TextField aria-label="Address" placeholder="https://" value={x.url} onChange={v => upd({...x, url: v})} size="S" styles={style({flexGrow: 1})} />
            </>
          )} />
      </Part>

      <Part title="Label / value pairs" tech="metadata[]" help="Shown in viewers, in this order. Viewers also list the date, length, people and subjects on their own.">
        <Rows items={d.pairs || []} onChange={v => set('pairs', v)} blank={{label: '', value: ''}} addLabel="Add pair"
          render={(x, upd) => (
            <>
              <TextField aria-label="Label" placeholder="Label" value={x.label} onChange={v => upd({...x, label: v})} size="S" styles={style({width: 140})} />
              <TextField aria-label="Value" placeholder="Value" value={x.value} onChange={v => upd({...x, value: v})} size="S" styles={style({flexGrow: 1})} />
            </>
          )} />
      </Part>

      <Part title="More Dublin Core" tech="dcterms:*" help="Place, period, audience, source, alternative title and the rest of the DCMI terms.">
        <Rows items={d.dcterms || []} onChange={v => set('dcterms', v)} blank={{term: 'spatial', value: ''}} addLabel="Add term"
          render={(x, upd) => (
            <>
              <Picker aria-label="Term" value={x.term} onChange={k => upd({...x, term: String(k)})} size="S" styles={style({width: 180})}>
                {res.data!.dcterms.map(t => <PickerItem key={t} id={t}>{t}</PickerItem>)}
              </Picker>
              <TextField aria-label="Value" value={x.value} onChange={v => upd({...x, value: v})} size="S" styles={style({flexGrow: 1})} />
            </>
          )} />
      </Part>
      <div className={style({paddingTop: 12})}>
        <Button variant="accent" onPress={save} isPending={saving}>Save</Button>
      </div>
    </div>
  );
}
