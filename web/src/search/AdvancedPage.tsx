// /find/advanced - Advanced search: a form for what the operators do, showing the search it writes as you fill it in
// (GET /api/search/compose), so the box's language is learned by using it.
import {useEffect, useState} from 'react';
import {get, qs} from '../api';
import {Page, PageHeader, Section} from '../components/Page';
import {navigate, useLocation} from '../router';
import {Field, findHref, useLanguage} from './model';
import {useValues} from './Tools';
import './search.css';

const WORDS = ['all', 'phrase', 'any', 'none'];
const HINT: Record<string, string> = {
  all: 'kitchen quote', phrase: '"twelve thousand"', any: 'contractor OR builder', none: '-draft', low: 'date:2019..2023', high: 'date:2019..2023', where: 'intitle:', person: 'person:', type: 'type:', filetype: 'filetype:',
  lang: 'lang:', folder: 'folder:', site: 'site:', collection: 'in:', tag: 'tag:', sender: 'from:', min: 'duration>=5m', max: 'duration<=60m'
};

function One({f, value, onChange}: {f: Field; value: string; onChange: (v: string) => void}) {
  let id = `adv-${f.param}`;
  let [near, setNear] = useState(false);
  let names = useValues(f.complete, near);
  return (
    <div className="fu-advfield">
      <label htmlFor={id}>{f.label}</label>
      {f.choices ? (
        <select id={id} value={value} onChange={e => onChange(e.target.value)}>
          {f.choices.map(c => <option key={c.id} value={c.id}>{c.label}</option>)}
        </select>
      ) : (
        <input id={id} value={value} placeholder={f.example} list={f.complete ? `${id}-list` : undefined} inputMode={['low', 'high', 'min', 'max'].includes(f.param) ? 'numeric' : undefined}
          onFocus={() => setNear(true)} onChange={e => onChange(e.target.value)} autoComplete="off" />
      )}
      {f.complete && <datalist id={`${id}-list`}>{(names || []).map(n => <option key={n} value={n} />)}</datalist>}
      <code aria-hidden>{HINT[f.param]}</code>
    </div>
  );
}

export default function AdvancedPage() {
  let {params} = useLocation();
  let language = useLanguage();
  // from the results: what was typed, and the tools picked
  let [form, setForm] = useState<Record<string, string>>(() => ({all: params.get('q') || '',
    ...Object.fromEntries(['person', 'type', 'filetype', 'lang', 'folder', 'site', 'collection', 'tag', 'min', 'max'].map(k => [k, params.get(k) || '']))}));
  let [line, setLine] = useState('');
  let query = qs(form);
  useEffect(() => {
    let ctl = new AbortController();
    let t = setTimeout(() => get<{q: string}>(`/api/search/compose${query}`, ctl.signal).then(r => setLine(r.q), () => {}), 100);
    return () => {
      clearTimeout(t);
      ctl.abort();
    };
  }, [query]);
  let fields = language?.advanced || [];
  let set = (k: string) => (v: string) => setForm(f => ({...f, [k]: v}));
  let field = (f: Field) => <One key={f.param} f={f} value={form[f.param] || ''} onChange={set(f.param)} />;
  let start = async () => {
    let r = await get<{q: string}>(`/api/search/compose${query}`).catch(() => ({q: line}));
    if (r.q) {
      navigate(findHref(r.q));
    }
  };
  return (
    <Page>
      <PageHeader title="Advanced search" />
      <form className="fu-adv" onSubmit={e => {
        e.preventDefault();
        start();
      }}>
        <div className="fu-advline">
          <div><span>Your search</span><output aria-live="polite">{line || 'Fill in any of these'}</output></div>
          <button type="submit" className="fu-btn fu-primary" disabled={!line}>Search</button>
        </div>
        <section aria-label="Find files with"><h2>Find files with</h2>{fields.filter(f => WORDS.includes(f.param)).map(field)}</section>
        <section aria-label="Then narrow it down"><h2>Then narrow it down</h2>{fields.filter(f => !WORDS.includes(f.param)).map(field)}</section>
      </form>
      <Section title="What you can type in any search box" attn="low">
        <div className="fu-ops">
          {(language?.operators || []).map(o => <a key={o.name + o.example} href={findHref(o.example)}><code>{o.example}</code><span>{o.about}</span></a>)}
        </div>
      </Section>
    </Page>
  );
}
