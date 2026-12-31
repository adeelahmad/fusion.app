// A rule for new email (ADR-204): which email it's for, and what to do with it. A search says which, or a model does
// (ADR-225): an AI that's asked one thing about each email, or a small one taught by a few of the person's own.
import {useState} from 'react';
import {post, useApi} from '../api';
import {AskEndpoint, AskOptions} from '../ask';
import {ago} from '../format';
import {Rule} from './model';

const HERE = /^https?:\/\/(localhost|127\.|\[::1\])/;
const onThisComputer = (e: AskEndpoint) => (e.base_url ? HERE.test(e.base_url) : ['fusion', 'ollama', 'lmstudio'].includes(e.provider));
/** How a rule names one of Ask's models. */
const named = (e: AskEndpoint) => (e.id !== 'main' && e.provider === 'fusion' ? `fusion:${e.model}` : e.id);

type How = 'search' | 'ai' | 'taught';
interface Tried {id: number; from: string; subject: string; dated: number | null; yes: boolean | null; sure: number | null; given: boolean}
interface Trial {emails: Tried[]; of: number; needs: number}

export function RuleForm({rule, folders, onSave, onCancel}: {rule: Rule; folders: string[]; onSave: (r: Rule, now: boolean) => Promise<void>; onCancel: () => void}) {
  let [r, setR] = useState(rule);
  let [how, setHow] = useState<How>(rule.by === 'examples' ? 'taught' : rule.ask ? 'ai' : 'search');
  let [now, setNow] = useState(!rule.id);
  let [busy, setBusy] = useState(false);
  let own = useApi<{folders: {name: string; shown: string}[]}>('/api/mail/boxes');
  let shown = (name: string) => own.data?.folders?.find(f => f.name === name)?.shown || name;
  let where = r.put === 'move' ? `move:${r.folder}` : r.put;
  let [yes, no] = [r.yes || [], r.no || []];
  // what's sent: only what the way picked needs
  let whole: Rule = {
    ...r,
    ask: how === 'ai' ? r.ask || '' : '',
    by: how === 'ai' ? (r.by === 'examples' ? '' : r.by || '') : how === 'taught' ? 'examples' : '',
    yes: how === 'taught' ? yes : [],
    no: how === 'taught' ? no : [],
    name: how === 'taught' ? r.name.trim() || 'Email like the ones I picked' : r.name
  };
  let ready = how === 'search' ? r.q.trim() : how === 'ai' ? whole.ask!.trim() : yes.length >= 2 && no.length >= 2;
  return (
    <form className="fu-mailform" onSubmit={async e => {
      e.preventDefault();
      setBusy(true);
      await onSave(whole, now);
      setBusy(false);
    }}>
      <fieldset>
        <legend>Which email is it for?</legend>
        {([['search', 'What a search finds'], ['ai', 'What an AI says it is'], ['taught', 'Email like some I pick']] as [How, string][]).map(([k, t]) => (
          <label key={k} className="fu-mailcheck"><input type="radio" name="how" checked={how === k} onChange={() => setHow(k)} />{t}</label>
        ))}
      </fieldset>
      {how === 'ai' && <AskOf r={r} setR={setR} />}
      {how === 'taught' && (
        <label>Name<input value={r.name} maxLength={120} autoComplete="off" placeholder="School news" onChange={e => setR({...r, name: e.target.value})} /></label>
      )}
      <label>{how === 'search' ? 'Email that matches' : 'Only look at email that matches (optional)'}<input value={r.q} autoFocus={how === 'search'} required={how === 'search'} maxLength={500} placeholder="from:shop.example" autoComplete="off" onChange={e => setR({...r, q: e.target.value})} />
        <small>As you’d search for it: from:, to:, subject:, has:attachment, words, OR.</small></label>
      {how !== 'search' && (
        <Trying
          key={how}
          rule={whole}
          taught={how === 'taught'}
          onPick={(id, is) => setR(x => ({...x, yes: [...(x.yes || []).filter(i => i !== id), ...(is === true ? [id] : [])], no: [...(x.no || []).filter(i => i !== id), ...(is === false ? [id] : [])]}))}
          onTeach={shown => {
            setR(x => ({...x, name: x.name || x.ask || '', yes: shown.filter(e => e.yes).map(e => e.id), no: shown.filter(e => e.yes === false).map(e => e.id)}));
            setHow('taught');
          }} />
      )}
      <label className="fu-mailcheck"><input type="checkbox" checked={r.read} onChange={e => setR({...r, read: e.target.checked})} />Mark as read</label>
      <label className="fu-mailcheck"><input type="checkbox" checked={r.star} onChange={e => setR({...r, star: e.target.checked})} />Star it</label>
      <label>Put it in<select value={where} onChange={e => {
        let v = e.target.value;
        setR({...r, put: v.startsWith('move:') ? 'move' : v as Rule['put'], folder: v.startsWith('move:') ? v.slice(5) : ''});
      }}>
        <option value="">Inbox, as usual</option>
        <option value="archive">Archive</option>
        {[...new Set([...folders, ...(r.put === 'move' ? [r.folder] : [])])].map(f => <option key={f} value={`move:${f}`}>{shown(f)}</option>)}
        <option value="spam">Spam</option>
        <option value="trash">Bin</option>
      </select></label>
      <label className="fu-mailcheck"><input type="checkbox" checked={now} onChange={e => setNow(e.target.checked)} />Do it to what’s in the inbox now too</label>
      <div>
        <button type="submit" className="fu-btn fu-primary fu-sm" disabled={busy || !ready || !(r.read || r.star || r.put)}>{busy ? 'Saving' : 'Save the rule'}</button>
        <button type="button" className="fu-btn fu-sm" onClick={onCancel}>Cancel</button>
      </div>
    </form>
  );
}

function AskOf({r, setR}: {r: Rule; setR: (r: Rule) => void}) {
  let models = useApi<AskOptions>('/api/ask/options').data?.endpoints || [];
  let by = r.by === 'examples' ? '' : r.by || '';
  let one = models.find(e => named(e) === by);
  return (
    <>
      <label>What has to be true of it<input value={r.ask || ''} autoFocus required maxLength={500} placeholder="It’s a bill or an invoice" autoComplete="off" onChange={e => setR({...r, ask: e.target.value})} />
        <small>One thing, said as if it’s so.</small></label>
      <label>Which AI<select value={by} onChange={e => setR({...r, by: e.target.value})}>
        <option value="">Small and quick, on this computer</option>
        {models.map(e => <option key={e.id} value={named(e)} disabled={!!e.problem}>{e.id === 'main' ? `The one in Settings › AI (${e.model || 'none yet'})` : `${e.label || e.id}${e.label === e.model || !e.model || e.provider === 'fusion' ? '' : ` (${e.model})`}`}</option>)}
        {by && !one && <option value={by}>{by}</option>}
      </select>
        <small>{!by ? 'Free, about a second for each email. It’s downloaded the first time (981 MB) and is best in English.'
          : one && !onThisComputer(one) ? `The start of each email is sent to ${one.label || one.provider}, which may cost money.`
            : 'It runs on this computer and takes some seconds for each email.'}</small></label>
    </>
  );
}

/** The newest email in the inbox and what the rule makes of it. For one that's taught, each is said yes or no to. */
function Trying({rule, taught, onPick, onTeach}: {rule: Rule; taught: boolean; onPick: (id: number, is: boolean | null) => void; onTeach: (shown: Tried[]) => void}) {
  let [shown, setShown] = useState<Tried[]>([]);
  let [of, setOf] = useState<number | null>(null);
  let [busy, setBusy] = useState(false);
  let [bad, setBad] = useState('');
  let load = async (more: boolean) => {
    setBusy(true);
    setBad('');
    try {
      let v = await post<Trial>('/api/mail/rules/try', {...rule, skip: more ? shown.length : 0});
      setShown(more ? [...shown, ...v.emails.filter(e => !shown.some(x => x.id === e.id))] : v.emails);
      setOf(v.of);
    } catch (e: any) {
      setBad(e?.message || String(e));
    }
    setBusy(false);
  };
  let said = (e: Tried) => (taught ? (rule.yes!.includes(e.id) ? true : rule.no!.includes(e.id) ? false : null) : e.yes);
  let enough = rule.yes!.length >= 2 && rule.no!.length >= 2;
  return (
    <section className="fu-mailtry" aria-label="Your newest email" aria-busy={busy}>
      {taught && <p>Say yes to a few emails it’s for and no to a few it isn’t. Two of each is enough to start, five is better. Fusion learns from them on this computer.</p>}
      {shown.length > 0 && (
        <ul>
          {shown.map(e => {
            let is = said(e);
            return (
              <li key={e.id} data-yes={is ?? undefined}>
                <div><b>{e.subject || '(no subject)'}</b><small>{e.from}{e.dated ? `, ${ago(e.dated)}` : ''}{taught && is === null && e.yes !== null ? `. It would say ${e.yes ? 'yes' : 'no'}` : ''}</small></div>
                {taught ? (
                  <span role="group" aria-label={`Is it for “${e.subject}”?`}>
                    <button type="button" className="fu-btn fu-sm" aria-pressed={is === true} onClick={() => onPick(e.id, is === true ? null : true)}>Yes</button>
                    <button type="button" className="fu-btn fu-sm" aria-pressed={is === false} onClick={() => onPick(e.id, is === false ? null : false)}>No</button>
                  </span>
                ) : <em>{is ? 'Yes' : 'No'}</em>}
              </li>
            );
          })}
        </ul>
      )}
      {of === 0 && <p>Nothing in your inbox to try it on.</p>}
      {bad && <p role="alert">{bad}</p>}
      <div>
        {(!taught || shown.length === 0 || enough) && <button type="button" className="fu-btn fu-sm" disabled={busy || (!taught && !rule.ask!.trim())} onClick={() => load(false)}>{busy ? 'Reading' : taught ? (shown.length ? 'See what it says now' : 'Show my newest email') : 'Try it on my newest email'}</button>}
        {shown.length > 0 && of !== null && shown.length < of && <button type="button" className="fu-btn fu-sm" disabled={busy} onClick={() => load(true)}>Show more</button>}
        {!taught && shown.length > 0 && <button type="button" className="fu-btn fu-sm" onClick={() => onTeach(shown)}>Not right? Teach it</button>}
      </div>
    </section>
  );
}

