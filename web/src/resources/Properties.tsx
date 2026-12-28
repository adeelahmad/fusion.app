// A file's properties, changed in place (ADR-066's metadata, the way an outliner like Logseq does it): what Fusion
// found out (title, date, author, where) and anything of your own (client, budget, due). A change is kept as yours, in
// the file's own metadata, and yours always win; the file itself and what was found stay, so a change can be put back.
import {useEffect, useRef, useState} from 'react';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {patch, useApi} from '../api';
import {date} from '../format';
import {LabelPicker} from '../share/SharePage';
import {Btn} from '../ui/fusion';

type Obj = Record<string, unknown>;
interface Meta {facts: Obj; sources: Record<string, string>; own: Obj}
interface Fact {source: string; producer: string; data: Obj}

/** The fields every file can have, in the order they're shown. */
const KNOWN: [string, string][] = [['title', 'Title'], ['dated', 'Date'], ['author', 'Author'], ['description', 'Description'], ['place', 'Where']];
/** Kept somewhere else on the page, or measured from the file itself. */
const ELSEWHERE = ['tags', 'title', 'dated', 'author', 'description', 'lat', 'lon', 'language', 'translations', 'width', 'height', 'duration', 'pages', 'items', 'privacy'];
const FROM: Record<string, string> = {embedded: 'from the file', sidecar: 'from the file beside it', fs: 'from its folder', derived: 'worked out', model: 'a model’s guess'};

const two = (n: number) => String(n).padStart(2, '0');
function dayOf(epoch: unknown): string {
  let d = new Date(Number(epoch) * 1000);
  return epoch == null || isNaN(d.getTime()) ? '' : `${String(d.getFullYear()).padStart(4, '0')}-${two(d.getMonth() + 1)}-${two(d.getDate())}`;
}

/** What was typed, as it's kept: a number, yes or no, a list ([a, b]) or text. */
export function valueOf(text: string): unknown {
  let t = text.trim();
  if (/^-?(0|[1-9]\d{0,14})(\.\d+)?$/.test(t)) {
    return Number(t);
  }
  if (/^(yes|true)$/i.test(t)) {
    return true;
  }
  if (/^(no|false)$/i.test(t)) {
    return false;
  }
  if (t.startsWith('[') && t.endsWith(']')) {
    return t.slice(1, -1).split(',').map(x => x.trim()).filter(Boolean).map(valueOf);
  }
  return t;
}
/** A value as it's typed. */
export function textOf(v: unknown): string {
  if (v == null) {
    return '';
  }
  if (typeof v === 'boolean') {
    return v ? 'yes' : 'no';
  }
  if (Array.isArray(v) && v.every(x => typeof x !== 'object')) {
    return `[${v.map(textOf).join(', ')}]`;
  }
  return typeof v === 'object' ? JSON.stringify(v) : String(v);
}

function placeOf(o: Obj): string {
  return typeof o.lat === 'number' && typeof o.lon === 'number' ? `${o.lat.toFixed(5)}, ${o.lon.toFixed(5)}` : '';
}

export function Properties({target, facts, onChanged}: {target: string; facts: Fact[]; onChanged?: () => void}) {
  let meta = useApi<Meta>(`/api/resources/${target}/metadata`);
  let used = useApi<{properties: {key: string; values: unknown[]}[]}>('/api/properties?limit=200');
  let [key, setKey] = useState('');
  let [value, setValue] = useState('');
  let m = meta.data;
  if (!m) {
    return meta.error ? <p className="fu-muted">{meta.error.message}</p> : null;
  }
  let own = m.own;
  let best = m.facts;
  let change = async (body: {set?: Obj; remove?: string[]}) => {
    try {
      await patch(`/api/resources/${target}/metadata`, body);
      meta.reload();
      used.reload();
      onChanged?.();
      return true;
    } catch (e: any) {
      ToastQueue.negative(e.message);
      return false;
    }
  };
  // what the best source other than you says
  let found = (k: string) => facts.find(f => f.source !== 'user' && f.data?.[k] != null)?.data[k];
  let mine = Object.keys(own).filter(k => !ELSEWHERE.includes(k));
  let known = used.data?.properties || [];
  let list = `fu-props-${target}`;
  let add = async () => {
    let k = key.trim();
    if (!k || !value.trim()) {
      return;
    }
    let same = known.find(p => p.key.toLowerCase() === k.toLowerCase())?.key || k;
    if (ELSEWHERE.includes(same.toLowerCase())) {
      ToastQueue.negative(`${same} is already on this page: change it there.`);
      return;
    }
    if (await change({set: {[same]: valueOf(value)}})) {
      setKey('');
      setValue('');
    }
  };
  let row = (k: string, label: string) => {
    let keys = k === 'place' ? ['lat', 'lon'] : [k];
    let yours = keys.some(x => x in own);
    let was = k === 'place' ? placeOf({lat: found('lat'), lon: found('lon')}) : k === 'dated' ? (found(k) != null ? date(Number(found(k))) : '') : textOf(found(k));
    let v = k === 'place' ? placeOf(best) : k === 'dated' ? dayOf(best.dated) : textOf(best[k]);
    let save = (t: string) => {
      if (t.trim() === '') {
        return change({remove: keys});
      }
      if (k === 'dated') {
        let [y, mo, d] = t.split('-').map(Number);
        return change({set: {dated: new Date(y, mo - 1, d, 12).getTime() / 1000}});
      }
      if (k === 'place') {
        let at = t.split(/[,\s]+/).filter(Boolean).map(Number);
        if (at.length !== 2 || at.some(isNaN) || Math.abs(at[0]) > 90 || Math.abs(at[1]) > 180) {
          ToastQueue.negative('Where is a latitude and a longitude, like 31.5880, 74.3107.');
          return Promise.resolve(false);
        }
        return change({set: {lat: at[0], lon: at[1]}});
      }
      return change({set: {[k]: KNOWN.some(([x]) => x === k) ? t.trim() : valueOf(t)}});
    };
    return (
      <div key={k} className="fu-prop">
        <dt>{label}</dt>
        <dd><Value label={label} value={v} shown={k === 'dated' && best.dated != null ? date(Number(best.dated)) : v}
          type={k === 'dated' ? 'date' : k === 'description' ? 'long' : 'text'} onSave={save} /></dd>
        <span className="fu-prop-end">
          {yours && was ? (
            <Btn small quiet title={`Fusion found: ${was}`} label={`Put ${label} back to what Fusion found`} onPress={() => change({remove: keys})}>Put back</Btn>
          ) : yours ? (
            <Btn small quiet label={`Take off ${label}`} onPress={() => change({remove: keys})}>Take off</Btn>
          ) : v && FROM[m!.sources[keys[0]]]}
        </span>
      </div>
    );
  };
  return (
    <>
      <dl className="fu-props">
        {KNOWN.map(([k, label]) => row(k, label))}
        {mine.map(k => row(k, k))}
      </dl>
      <LabelPicker value={['private', 'shareable', 'public'].find(l => l === String(own.privacy ?? '').trim().toLowerCase()) || 'none'} onChange={v => change(v === 'none' ? {remove: ['privacy']} : {set: {privacy: v}})} />
      <form className="fu-prop-add" onSubmit={e => {
        e.preventDefault();
        add();
      }}>
        <input className="fu-input" aria-label="New property’s name" placeholder="Property (client)" value={key} list={list} onChange={e => setKey(e.target.value)} />
        <input className="fu-input" aria-label="New property’s value" placeholder="Value" value={value} list={`${list}-v`} onChange={e => setValue(e.target.value)} />
        <Btn small type="submit" disabled={!key.trim() || !value.trim()}>Add property</Btn>
        <datalist id={list}>{known.filter(p => !(p.key in own) && !ELSEWHERE.includes(p.key)).map(p => <option key={p.key} value={p.key} />)}</datalist>
        <datalist id={`${list}-v`}>
          {(known.find(p => p.key.toLowerCase() === key.trim().toLowerCase())?.values || []).map(v => <option key={String(v)} value={textOf(v)} />)}
        </datalist>
      </form>
    </>
  );
}

/** A value: press it to change it, Enter (or leaving it) keeps the change, Esc leaves it as it was. */
function Value({label, value, shown, type, onSave}: {
  label: string;
  value: string;
  shown: string;
  type: 'text' | 'long' | 'date';
  onSave: (text: string) => Promise<boolean>;
}) {
  let [text, setText] = useState<string | null>(null);
  let button = useRef<HTMLButtonElement>(null);
  let back = useRef(false);
  let open = text != null;
  useEffect(() => {
    if (!open && back.current) {
      back.current = false;
      button.current?.focus();
    }
  }, [open]);
  if (text == null) {
    return (
      <button ref={button} type="button" className="fu-prop-value" data-empty={shown ? undefined : ''}
        aria-label={shown ? `${label}: ${shown}. Change it` : `Add ${label}`} onClick={() => setText(value)}>
        {shown || 'Add'}
      </button>
    );
  }
  let keep = async () => {
    if (text!.trim() === value.trim() || await onSave(text!)) {
      setText(null);
    }
  };
  let props = {
    'aria-label': label, value: text, autoFocus: true,
    onBlur: () => {
      if (!back.current) {
        keep();
      }
    },
    onKeyDown: (e: React.KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.stopPropagation();
        back.current = true;
        setText(null);
      } else if (e.key === 'Enter' && !(type === 'long' && e.shiftKey)) {
        e.preventDefault();
        (e.target as HTMLElement).blur();
      }
    },
  };
  return type === 'long'
    ? <textarea className="fu-input" rows={3} {...props} onChange={e => setText(e.target.value)} />
    : <input className="fu-input" type={type} {...props} onChange={e => setText(e.target.value)} />;
}
