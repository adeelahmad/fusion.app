// A contact written down or changed: a name, and whatever else is known, one line each. Everything can be left out.
import {useId, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content, Dialog, Heading} from '@react-spectrum/s2/Dialog';
import {post, put} from '../api';
import {Line} from '../shell/icons';
import {Btn} from '../ui/fusion';
import {Address, blank, Book, daySaid, Detail, Details, KINDS, OneContact, remove} from './contactBook';
import {oops, told} from './paperwork';
import './papers.css';
import './contacts.css';

type Row = Detail & {key: number};
let last = 0;
const lined = (f: Detail): Row => ({...f, value: f.kind === 'date' ? daySaid(f.value) : f.value, key: ++last});
const NOWHERE: Address = {street: '', city: '', region: '', postcode: '', country: ''};
const start = (d: Details): Row[] => {
  let all = d.fields.map(lined);
  // a phone and an email to fill in, where there's neither
  for (let kind of ['email', 'phone'] as const) {
    if (!all.some(f => f.kind === kind)) {
      all.unshift(lined({kind, label: kind === 'phone' ? 'mobile' : 'home', value: ''}));
    }
  }
  return all;
};

/** (What's typed is kept above the Dialog: S2 draws a dialog's children once for each of its parts.) */
export function ContactForm({contact: was, with: given, books = [], onDone}: {contact?: OneContact; with?: Partial<Details>; books?: Book[]; onDone?: (c: OneContact) => void}) {
  let id = useId();
  let [d, setD] = useState<Details>(() => blank({...given, ...was?.details, birthday: daySaid(was?.details.birthday || '')}));
  let [lines, setLines] = useState(() => start(blank({...given, ...was?.details})));
  let [labels, setLabels] = useState(d.labels.join(', '));
  let [more, setMore] = useState(!!(d.prefix || d.middle || d.suffix || d.nickname || d.department));
  let writable = books.filter(b => b.writable && b.used);
  let [book, setBook] = useState(() => writable.find(b => b.main)?.id || '');
  let [busy, setBusy] = useState(false);
  let set = (k: keyof Details) => (e: {target: {value: string}}) => setD({...d, [k]: e.target.value});
  let change = (key: number, to: Partial<Detail>) => setLines(all => all.map(l => (l.key === key ? {...l, ...to} : l)));
  let filled = lines.filter(l => (l.kind === 'address' ? Object.values(l.address || NOWHERE).some(v => v.trim()) : l.value.trim()));
  let ready = [d.given, d.family, d.nickname, d.company].some(v => v.trim()) || filled.length > 0;
  let save = async (close: () => void) => {
    if (!ready || busy) {
      return;
    }
    setBusy(true);
    try {
      let old = was?.details;
      let parts = (['prefix', 'given', 'middle', 'family', 'suffix', 'nickname', 'company', 'business'] as const).some(k => d[k] !== (old || blank())[k]);
      let body = {
        ...d, name: parts || !old ? '' : old.name, labels: labels.split(',').map(l => l.trim()).filter(Boolean),
        fields: filled.map(({key: _, ...l}) => l)
      };
      let c = was ? await put<OneContact>(`/api/contacts/${was.ref}`, body) : await post<OneContact>('/api/contacts', {...body, book});
      if (was) {
        told('Saved.');
      } else {
        told(`${c.name} is in your contacts.`, () => remove([c.ref], c.name));
      }
      onDone?.(c);
      close();
    } catch (e) {
      oops(e);
      setBusy(false);
    }
  };
  let name = (k: 'given' | 'family' | 'prefix' | 'middle' | 'suffix' | 'nickname' | 'company' | 'department' | 'job', label: string, first = false) => (
    <label>{label}<input value={d[k]} autoFocus={first} autoComplete="off" maxLength={200} onChange={set(k)} /></label>
  );
  return (
    <Dialog size="L">{({close}) => (
      <>
        <Heading slot="title">{was?.cards.length ? `Change ${was.name}` : was ? `How to reach ${was.name}` : 'New contact'}</Heading>
        <Content>
          <form className="fu-paperform" onSubmit={e => {
            e.preventDefault();
            void save(close);
          }}>
            {!d.business && <div className="fu-paperpair">{name('given', 'First name', !was)}{name('family', 'Last name')}</div>}
            {more && !d.business && <>
              <div className="fu-paperpair">{name('prefix', 'Title')}{name('middle', 'Middle name')}</div>
              <div className="fu-paperpair">{name('suffix', 'After the name')}{name('nickname', 'Nickname')}</div>
            </>}
            <div className="fu-paperpair">{name('company', 'Company')}{!d.business && name('job', 'Job')}</div>
            {more && name('department', 'Department')}
            <label className="fu-contactcheck"><input type="checkbox" checked={d.business} onChange={e => setD({...d, business: e.target.checked})} />This is a company or a place, not a person</label>
            {KINDS.map(({kind, name: what, labels: usual, type, hint}) => {
              let mine = lines.filter(l => l.kind === kind);
              return mine.length > 0 && (
                <fieldset key={kind}>
                  <legend>{what}</legend>
                  <datalist id={`${id}${kind}`}>{usual.map(u => <option key={u} value={u} />)}</datalist>
                  {mine.map((l, n) => (
                    <div className="fu-contactline" key={l.key} data-wide={kind === 'address' || undefined}>
                      <input aria-label={`${what} ${n + 1}, what it is`} list={`${id}${kind}`} value={l.label} placeholder="Label" autoComplete="off" onChange={e => change(l.key, {label: e.target.value})} />
                      {kind === 'address' ? <Where at={l.address || NOWHERE} n={n + 1} onChange={address => change(l.key, {address})} />
                        : <input aria-label={`${what} ${n + 1}`} value={l.value} type={type === 'tel' ? 'tel' : 'text'} inputMode={type as 'tel' | 'email' | 'url' | undefined} placeholder={hint} autoComplete="off" autoCapitalize={type ? 'off' : undefined} spellCheck={!type && undefined} onChange={e => change(l.key, {value: e.target.value})} />}
                      <button type="button" className="fu-iconbtn" aria-label={`Take ${what.toLowerCase()} ${n + 1} out`} onClick={() => setLines(lines.filter(x => x.key !== l.key))}><Line name="close" size={18} /></button>
                    </div>
                  ))}
                </fieldset>
              );
            })}
            <div className="fu-contactadd" role="group" aria-label="Add a detail">
              {KINDS.map(k => <Btn key={k.kind} small onPress={() => setLines([...lines, lined({kind: k.kind, label: lines.some(l => l.kind === k.kind) ? '' : k.labels[0], value: ''})])}>{`+ ${k.add}`}</Btn>)}
              {!more && !d.business && <Btn small onPress={() => setMore(true)}>+ More names</Btn>}
            </div>
            <div className="fu-paperpair">
              {!d.business && <label>Birthday<input value={d.birthday} placeholder="3 April 1990, or 3 April" autoComplete="off" onChange={set('birthday')} /></label>}
              <label>Labels<input value={labels} placeholder="Family, Work" autoComplete="off" onChange={e => setLabels(e.target.value)} /></label>
            </div>
            <label>Note<textarea value={d.note} rows={3} onChange={set('note')} /></label>
            {!was && writable.length > 1 && <label>Keep it in<select value={book} onChange={e => setBook(e.target.value)}>{writable.map(b => <option key={b.id} value={b.id}>{b.name}</option>)}</select></label>}
            <button type="submit" hidden />
          </form>
        </Content>
        <ButtonGroup>
          <Button variant="secondary" onPress={close}>Cancel</Button>
          <Button variant="accent" isPending={busy} isDisabled={!ready} onPress={() => save(close)}>{was ? 'Save' : 'Create'}</Button>
        </ButtonGroup>
      </>
    )}</Dialog>
  );
}

function Where({at, n, onChange}: {at: Address; n: number; onChange: (a: Address) => void}) {
  let one = (k: keyof Address, label: string) => <input aria-label={`Address ${n}, ${label.toLowerCase()}`} placeholder={label} value={at[k]} autoComplete="off" onChange={e => onChange({...at, [k]: e.target.value})} />;
  return (
    <div className="fu-contactwhere">
      <textarea aria-label={`Address ${n}, street`} placeholder="Street" rows={2} value={at.street} onChange={e => onChange({...at, street: e.target.value})} />
      {one('city', 'City')}{one('region', 'State or region')}{one('postcode', 'Postcode')}{one('country', 'Country')}
    </div>
  );
}
