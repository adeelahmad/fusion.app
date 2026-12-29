// /papers/setup - the sections documents go in, and the kinds Fusion recognises: added, renamed, moved and taken away
// (ADR-193). Taking one away never deletes a document, and Fusion's own can be put back.
import {useId, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content, Dialog, DialogContainer, Heading} from '@react-spectrum/s2/Dialog';
import {del, post, put, qs, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {useEvents} from '../events';
import {plural} from '../format';
import {followJob} from '../jobs';
import {Act, List, PlacePage, Row} from '../place/parts';
import {Btn} from '../ui/fusion';
import {oops, told} from './paperwork';
import './papers.css';

interface Def {key: string; label: string; kind: 'text' | 'date' | 'id'; hidden: boolean}
interface Section {id: string; name: string; own: boolean; removed: boolean; count: number; kinds: number; fixed: boolean}
interface Kind {id: string; name: string; section: string; section_name: string; own: boolean; removed: boolean; words: string[]; known: string[]; fields: Def[]; renews: boolean; notice: number; count: number}
interface Setup {sections: Section[]; types: Kind[]; fields: Def[]}

const SECTIONS = '/api/papers/sections';
const TYPES = '/api/papers/types';

function NameDialog({title, name, onSave}: {title: string; name?: string; onSave: (name: string) => Promise<unknown>}) {
  let [to, setTo] = useState(name || '');
  return (
    <Dialog size="S">{({close}) => {
      let save = () => {
        if (to.trim()) {
          onSave(to.trim()).then(close, oops);
        }
      };
      return (
        <>
          <Heading slot="title">{title}</Heading>
          <Content><form className="fu-paperform" onSubmit={e => {
            e.preventDefault();
            save();
          }}><label>Name<input autoFocus value={to} maxLength={60} onChange={e => setTo(e.target.value)} /></label></form></Content>
          <ButtonGroup><Button variant="secondary" onPress={close}>Cancel</Button><Button variant="accent" isDisabled={!to.trim()} onPress={save}>Save</Button></ButtonGroup>
        </>
      );
    }}</Dialog>
  );
}

/** Takes a section away: what's in it goes where the person says. */
function DropSection({s, all}: {s: Section; all: Section[]}) {
  let others = all.filter(x => x.id !== s.id && !x.removed);
  let [to, setTo] = useState(others.find(x => x.fixed)?.id || others[0]?.id || '');
  let holds = [s.count && plural(s.count, 'document'), s.kinds && `${s.kinds} ${s.kinds === 1 ? 'kind' : 'kinds'}`].filter(Boolean).join(' and ');
  return (
    <Dialog size="S">{({close}) => (
      <>
        <Heading slot="title">{`Take away “${s.name}”?`}</Heading>
        <Content><div className="fu-paperform">
          <p>{holds ? `It has ${holds}. They move to the section you pick; nothing is deleted.` : 'Nothing is in it.'}</p>
          {!!holds && <label>Move them to<select value={to} onChange={e => setTo(e.target.value)}>{others.map(x => <option key={x.id} value={x.id}>{x.name}</option>)}</select></label>}
        </div></Content>
        <ButtonGroup><Button variant="secondary" onPress={close}>Keep it</Button><Button variant="accent" onPress={() => {
          del(`${SECTIONS}${qs({id: s.id, to})}`).then(() => {
            told(`“${s.name}” is taken away.`);
            close();
          }, oops);
        }}>Take it away</Button></ButtonGroup>
      </>
    )}</Dialog>
  );
}

interface Line extends Omit<Def, 'key'> {key?: string; id: string}
let made = 0;

/** A kind of document: its name, where it goes, the words on it that tell it, and what's read off it. */
function KindForm({kind: k, section, d}: {kind?: Kind; section?: string; d: Setup}) {
  let id = useId();
  let [name, setName] = useState(k?.name || '');
  let [where, setWhere] = useState(k?.section || section || 'other');
  let [words, setWords] = useState((k?.words || []).join('\n'));
  let [fields, setFields] = useState<Line[]>(() => (k?.fields || []).map(f => ({...f, id: `k${++made}`})));
  let [renews, setRenews] = useState(k?.renews ?? false);
  let [notice, setNotice] = useState(String(k?.notice ?? 30));
  let [busy, setBusy] = useState(false);
  let change = (of: string, to: Partial<Line>) => setFields(fs => fs.map(f => (f.id === of ? {...f, ...to} : f)));
  return (
    <Dialog size="L">{({close}) => {
      let save = async () => {
        if (!name.trim() || busy) {
          return;
        }
        setBusy(true);
        try {
          let list = words.split(/[\n,]/).map(w => w.trim()).filter(Boolean);
          await put(TYPES, {
            ...(k ? {id: k.id} : {}), name: name.trim(), section: where, words: list, renews, notice: Number(notice) || 0,
            fields: fields.filter(f => f.label.trim()).map(({key, label, kind, hidden}) => ({key, label: label.trim(), kind, hidden}))
          });
          told(k ? 'Saved.' : `Fusion now knows “${name.trim()}”.${list.length ? ' It is looking for them in your files.' : ''}`);
          close();
          if (list.join() !== (k?.words || []).join()) {
            // what's already in the library is looked at again: rules only, on this computer
            post<{job: string}>('/api/papers/look').then(r => followJob(r.job, () => {})).catch(oops);
          }
        } catch (e) {
          oops(e);
          setBusy(false);
        }
      };
      return (
        <>
          <Heading slot="title">{k ? `Change “${k.name}”` : 'Add a kind of document'}</Heading>
          <Content>
            <form className="fu-paperform" onSubmit={e => {
              e.preventDefault();
              void save();
            }}>
              <div className="fu-paperpair">
                <label>Name<input autoFocus value={name} maxLength={60} placeholder="Swimming certificate" onChange={e => setName(e.target.value)} /></label>
                <label>Section<select value={where} onChange={e => setWhere(e.target.value)}>{d.sections.filter(s => !s.removed).map(s => <option key={s.id} value={s.id}>{s.name}</option>)}</select></label>
              </div>
              <label>Words on it<textarea rows={3} value={words} aria-describedby={`${id}w`} placeholder={'swimming certificate\nlearn to swim'} onChange={e => setWords(e.target.value)} /></label>
              <p className="fu-muted" id={`${id}w`}>{`One a line. A file with one of these on it is suggested as this kind.${k?.known.length ? ` Fusion already goes by: ${k.known.join(', ')}.` : ' Without any, you pick this kind yourself.'}`}</p>
              <fieldset>
                <legend>What to read off it</legend>
                {fields.map(f => (
                  <div className="fu-paperfield fu-kindfield" key={f.id}>
                    <input aria-label="Name of the field" value={f.label} list={`${id}f`} maxLength={60} placeholder="Name of the field" onChange={e => {
                      let known = d.fields.find(x => x.label === e.target.value);
                      change(f.id, known ? {label: known.label, kind: known.kind, hidden: known.hidden} : {label: e.target.value});
                    }} />
                    <select aria-label={`What ${f.label || 'the field'} is`} value={f.kind} onChange={e => change(f.id, {kind: e.target.value as Def['kind']})}><option value="text">Words</option><option value="date">A date</option><option value="id">A number</option></select>
                    <label className="fu-kindcheck"><input type="checkbox" checked={f.hidden} aria-label={`Keep ${f.label || 'this field'} hidden`} onChange={e => change(f.id, {hidden: e.target.checked})} />Hidden</label>
                    <Btn label={`Remove ${f.label || 'this field'}`} onPress={() => setFields(fs => fs.filter(x => x.id !== f.id))}>Remove</Btn>
                  </div>
                ))}
                <datalist id={`${id}f`}>{d.fields.filter(x => !fields.some(f => f.key === x.key)).map(x => <option key={x.key} value={x.label} />)}</datalist>
                <button type="button" className="fu-link" onClick={() => setFields(fs => [...fs, {id: `k${++made}`, label: '', kind: 'text', hidden: false}])}>Add a field</button>
              </fieldset>
              <label className="fu-kindcheck"><input type="checkbox" checked={renews} onChange={e => setRenews(e.target.checked)} />A newer one takes the place of the old one</label>
              <label>Days before it expires to tell me<input value={notice} inputMode="numeric" maxLength={4} onChange={e => setNotice(e.target.value.replace(/\D/g, ''))} /></label>
              <button type="submit" hidden />
            </form>
          </Content>
          <ButtonGroup><Button variant="secondary" onPress={close}>Cancel</Button><Button variant="accent" isPending={busy} isDisabled={!name.trim()} onPress={save}>{k ? 'Save' : 'Add'}</Button></ButtonGroup>
        </>
      );
    }}</Dialog>
  );
}

type Open = {what: 'section'; s?: Section} | {what: 'drop'; s: Section} | {what: 'kind'; k?: Kind; section?: string};

export default function PaperSetup() {
  let res = useApi<Setup>('/api/papers/setup');
  useEvents(ev => {
    if (ev?.type === 'papers') {
      res.reload();
    }
  });
  let [open, setOpen] = useState<Open | null>(null);
  let d = res.data;
  let shown = (d?.sections || []).filter(s => !s.removed);
  let move = (i: number, by: number) => {
    let ids = shown.map(s => s.id);
    [ids[i], ids[i + by]] = [ids[i + by], ids[i]];
    put(SECTIONS, {order: ids}).then(res.reload, oops);
  };
  let dropKind = (k: Kind) => del(`${TYPES}${qs({id: k.id})}`).then(() => told(`“${k.name}” isn’t suggested any more. ${k.count ? 'Those you filed stay.' : ''}`.trim(), () => put(TYPES, {id: k.id})), oops);
  let away = [...(d?.sections || []).filter(s => s.removed).map(s => ({id: s.id, name: s.name, to: SECTIONS, is: 'Section'})), ...(d?.types || []).filter(k => k.removed).map(k => ({id: k.id, name: k.name, to: TYPES, is: 'Kind'}))];
  return (
    <PlacePage title="Sections and kinds" lead="Where your documents go, and what Fusion recognises. Make them yours: taking one away never deletes a document."
      actions={<><Act main icon="add" onPress={() => setOpen({what: 'section'})}>Add a section</Act><Act icon="add" onPress={() => setOpen({what: 'kind'})}>Add a kind</Act><Act icon="doc" href="/papers">Documents</Act></>}>
      <ErrorNote error={res.error} onRetry={res.reload} />
      {!d && !res.error && <Loading label="Reading the sections" />}
      {d && shown.map((s, i) => {
        let kinds = d!.types.filter(k => !k.removed && k.section === s.id);
        return (
          <List key={s.id} title={s.name} note={s.count ? plural(s.count, 'document') : ''} actions={<span className="fu-setupacts">
            <Btn label={`Rename ${s.name}`} onPress={() => setOpen({what: 'section', s})}>Rename</Btn>
            {i > 0 && <Btn label={`Move ${s.name} up`} onPress={() => move(i, -1)}>Up</Btn>}
            {i + 1 < shown.length && <Btn label={`Move ${s.name} down`} onPress={() => move(i, 1)}>Down</Btn>}
            {!s.fixed && <Btn label={`Take away ${s.name}`} onPress={() => setOpen({what: 'drop', s})}>Take away</Btn>}
          </span>} empty={kinds.length ? undefined : <p>No kinds here. <button type="button" className="fu-link" onClick={() => setOpen({what: 'kind', section: s.id})}>{`Add one to ${s.name}`}</button></p>}>
            {kinds.map(k => <Row key={k.id} icon="doc" title={k.name} meta={[k.count ? plural(k.count, 'document') : '', [...k.words, ...k.known].slice(0, 3).join(', ')].filter(Boolean).join(' · ')}
              onPick={() => setOpen({what: 'kind', k})} end={<Btn label={`Take away ${k.name}`} onPress={() => void dropKind(k)}>Take away</Btn>} />)}
          </List>
        );
      })}
      {away.length > 0 && <List title="Taken away" note={away.length}>{away.map(x => <Row key={x.to + x.id} title={x.name} meta={x.is} end={<Btn label={`Put back ${x.name}`} onPress={() => void put(x.to, {id: x.id}).then(() => told(`“${x.name}” is back.`), oops)}>Put back</Btn>} />)}</List>}
      <DialogContainer onDismiss={() => setOpen(null)}>
        {open?.what === 'section' ? <NameDialog title={open.s ? `Rename “${open.s.name}”` : 'Add a section'} name={open.s?.name} onSave={name => put(SECTIONS, {id: open.s?.id, name}).then(() => told(open.s ? `Now called “${name}”.` : `“${name}” is added.`))} />
          : open?.what === 'drop' ? <DropSection s={open.s} all={d!.sections} />
            : open?.what === 'kind' ? <KindForm kind={open.k} section={open.section} d={d!} /> : null}
      </DialogContainer>
    </PlacePage>
  );
}
