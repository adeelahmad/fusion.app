// /inbox - your email (ADR-196): the whole mailbox laid out as Gmail does it, so there's nothing to learn. Folders on the
// left, conversations beside them, one opened in their place, and writing in a window at the bottom. Everything Fusion
// adds is one press away: an attachment or an email into Documents, @ in what you write, who it's about.
import {useCallback, useEffect, useMemo, useRef, useState} from 'react';
import {post, put, qs, useApi} from '../api';
import {useEvents} from '../events';
import {plural} from '../format';
import {navigate, setParams, useLocation} from '../router';
import {Empty, ErrorNote, Loading} from '../components/Page';
import {Line} from '../shell/icons';
import {PHONE, useMedia} from '../shell/Shell';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {act, Act, Box, Boxes, Draft, Folder, keep, MailAccount, off, onUndo, oops, Row, Rule, View, VIEWS} from './model';
import {Menu, Tap, When} from './bits';
import {Begin, Compose} from './Compose';
import {Conversation} from './Conversation';
import {Conversations, Drafts, RowAct} from './List';
import {Keys} from './Keys';
import {Mine} from './Mine';
import './mail.css';

const PER = 50;
const SIGNS: [string, string][] = [
  ['from:ada', 'From someone'], ['to:ada', 'To someone'], ['subject:invoice', 'In the subject'], ['has:attachment', 'With files'], ['filename:pdf', 'A file by its name or kind'],
  ['is:unread', 'Not read yet'], ['is:starred', 'Starred'], ['is:important', 'Important'], ['after:2026-01-01', 'Since a day'], ['before:2026-06-30', 'Until a day'], ['older_than:1y', 'Older than a year'], ['"exact words"', 'These words together'], ['-newsletter', 'Without a word'],
  ['from:ada OR from:bob', 'One or the other'], ['larger:5M', 'Large ones']
];

function asked(params: URLSearchParams) {
  let v = params.get('view') as View | null;
  return {
    view: v && (v === 'folder' || v === 'anywhere' || VIEWS.some(x => x.id === v)) ? v : 'inbox' as View,
    folder: params.get('folder') || '', account: params.get('account') || '', q: params.get('q') || '', tab: params.get('tab') === 'mailings' ? 'mailings' : 'primary',
    page: Math.max(0, Number(params.get('page')) || 0), id: Number(params.get('id')) || 0
  };
}

export default function MailPage() {
  let {params} = useLocation();
  let a = asked(params);
  let phone = useMedia(PHONE);
  let accounts = useApi<{accounts: MailAccount[]}>('/api/mail');
  let boxes = useApi<Boxes>('/api/mail/boxes');
  let tabs = a.view === 'inbox' && !a.q;
  let query = {view: a.view === 'inbox' && a.q ? 'archive' : a.view, folder: a.folder, account: a.account, q: a.q, tab: tabs ? a.tab : null, off: a.q ? off() : null};
  let path = `/api/mail/box${qs({...query, offset: a.page * PER, limit: PER})}`;
  let box = useApi<Box>(path);
  let drafts = useApi<{drafts: Draft[]}>(a.view === 'drafts' ? '/api/mail/drafts' : null);
  let [picked, setPicked] = useState<Set<number>>(new Set());
  let [every, setEvery] = useState(false);
  let last = useRef(-1);
  let [at, setAt] = useState(-1);
  let [writing, setWriting] = useState<{key: number; begin: Begin}[]>([]);
  let [side, setSide] = useState(false);
  let [keys, setKeys] = useState(false);
  let [mine, setMine] = useState<{rule?: Partial<Rule>} | null>(null);
  let [q, setQ] = useState(a.q);
  let [signs, setSigns] = useState(false);
  let search = useRef<HTMLInputElement>(null);
  let scroll = useRef<HTMLDivElement>(null);
  let n = useRef(0);

  let reload = useCallback(() => {
    box.reload();
    boxes.reload();
    drafts.reload();
  }, [box.reload, boxes.reload, drafts.reload]);
  // (many messages coming in are one look)
  let soon = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEvents(ev => {
    if (ev.type === 'mail.changed' || ev.type === 'mail.taken' || ev.type === 'open') {
      if (!soon.current) {
        soon.current = setTimeout(() => {
          soon.current = null;
          reload();
        }, 600);
      }
    }
  });
  useEffect(() => onUndo(reload), [reload]);
  let where = `${a.view}|${a.folder}|${a.account}|${a.q}|${a.tab}|${a.page}`;
  useEffect(() => {
    setPicked(new Set());
    setEvery(false);
    setAt(-1);
    setQ(a.q);
    setSide(false);
    scroll.current?.scrollTo({top: 0});
  }, [where]);  // eslint-disable-line react-hooks/exhaustive-deps

  let list = useMemo(() => accounts.data?.accounts || [], [accounts.data]);
  let me = useMemo(() => new Set(list.map(x => x.user.toLowerCase())), [list]);
  let rows = box.data?.items || [];
  let total = box.data?.total || 0;
  let old = !!box.data && box.loading && box.data.view !== query.view;
  let href = useCallback((r: Row) => {
    let p = new URLSearchParams(window.location.search);
    p.set('id', String(r.id));
    p.delete('show');
    return `/inbox?${p}`;
  }, []);
  let begin = useCallback((b: Begin) => {
    setWriting(w => {
      let same = w.find(x => JSON.stringify(x.begin) === JSON.stringify(b) && !('mode' in b && b.mode === 'new'));
      return same ? w : [...w.slice(-2), {key: ++n.current, begin: b}];
    });
  }, []);
  let open = useCallback((r: Row) => {
    if (a.view === 'drafts') {
      begin({mode: 'draft', about: r.id});
    } else {
      navigate(href(r), {keepScroll: true});
    }
  }, [a.view, begin, href]);
  let go = (view: View, more: {folder?: string; account?: string} = {}) => navigate(`/inbox${qs({view: view === 'inbox' ? null : view, folder: more.folder, account: more.account ?? (a.account || null)})}`);

  // a link from elsewhere: /inbox?to=ada@example.com, ?compose=1
  // (with no account the page says how to add one, and there's nothing to write from)
  useEffect(() => {
    let to = params.get('to');
    if (accounts.data && (to || params.get('compose'))) {
      if (list.length) {
        begin({mode: 'new', to: to || '', subject: params.get('subject') || ''});
      }
      setParams({to: null, compose: null, subject: null}, {replace: true});
    }
  }, [accounts.data]);  // eslint-disable-line react-hooks/exhaustive-deps

  let chosen = rows.filter(r => picked.has(r.thread));
  let run = async (what: Act, more: {to?: string; until?: number} = {}, of: Row[] = chosen) => {
    let all = every && of === chosen;
    if (!of.length) {
      return;
    }
    let gone = !['read', 'unread', 'star', 'unstar'].includes(what);
    let ids = new Set(of.map(r => r.thread));
    // it shows at once; the server is asked behind it
    box.setData(b => b && {...b, total: gone ? b.total - of.length : b.total, items: gone ? b.items.filter(r => !ids.has(r.thread)) : b.items.map(r => (!ids.has(r.thread) ? r
      : {...r, unread: what === 'unread' ? true : what === 'read' ? false : r.unread, starred: what === 'star' ? true : what === 'unstar' ? false : r.starred}))});
    if (of === chosen) {
      setPicked(new Set());
      setEvery(false);
    }
    try {
      await act(what, of.map(r => r.id), {...more, ...(a.view === 'folder' && what === 'move' ? {from: a.folder} : {}), ...(all ? {every: true, ...query, n: total} as any : {})});
    } catch (e) {
      oops(e);
    }
    reload();
  };
  let pick = useCallback((r: Row, on: boolean, range: boolean) => {
    let i = rows.indexOf(r);
    setEvery(false);
    setPicked(p => {
      let next = new Set(p);
      let from = range && last.current >= 0 ? last.current : i;
      for (let j = Math.min(from, i); j <= Math.max(from, i); j++) {
        if (on) {
          next.add(rows[j].thread);
        } else {
          next.delete(rows[j].thread);
        }
      }
      last.current = i;
      return next;
    });
  }, [rows]);
  let one = useRef(run);
  one.current = run;
  let onAct = useCallback((r: Row, what: RowAct) => {
    one.current(what, {}, [r]);
  }, []);
  let onSnooze = useCallback((r: Row, when: Date | null) => {
    one.current(when ? 'snooze' : 'unsnooze', when ? {until: when.getTime() / 1000} : {}, [r]);
  }, []);

  let here = rows.findIndex(r => r.ids.includes(a.id) || r.id === a.id);
  // where an archived conversation was, so the next one can take its place
  let spot = useRef(-1);
  if (here >= 0) {
    spot.current = here;
  }
  let step = (by: 1 | -1) => {
    let r = rows[(here >= 0 ? here : spot.current - (by > 0 ? 1 : 0)) + by];
    if (r) {
      setAt(rows.indexOf(r));
      navigate(href(r), {replace: true, keepScroll: true});
    }
  };
  let back = () => {
    if (here >= 0) {
      setAt(here);
    }
    setParams({id: null, show: null});
  };

  // the keys Gmail has
  let press = useRef<(e: KeyboardEvent) => void>(() => {});
  press.current = e => {
    let el = e.target as HTMLElement;
    if (e.metaKey || e.ctrlKey || e.altKey || e.isComposing || (['INPUT', 'TEXTAREA', 'SELECT'].includes(el.tagName) && (el as HTMLInputElement).type !== 'checkbox') || el.isContentEditable || el.closest('[role=dialog], [role=menu], dialog')) {
      return;
    }
    let k = e.key;
    let took = true;
    if (k === '/') {
      search.current?.focus();
      search.current?.select();
    } else if (k === 'c') {
      begin({mode: 'new'});
    } else if (k === '?') {
      setKeys(true);
    } else if (a.id) {
      took = !window.dispatchEvent(new CustomEvent('fu-mail-key', {detail: k, cancelable: true}));
    } else {
      let r = rows[at];
      let some = chosen.length ? chosen : r ? [r] : [];
      let away = a.view === 'trash' || a.view === 'spam';
      if (k === 'j' || k === 'k') {
        let to = Math.max(0, Math.min(rows.length - 1, at + (k === 'j' ? 1 : -1)));
        setAt(to);
        document.getElementById(`fu-mail-${rows[to]?.thread}`)?.focus();
      } else if ((k === 'o') && r) {
        open(r);
      } else if (k === 'x' && r) {
        pick(r, !picked.has(r.thread), false);
      } else if (k === 'e' && some.length) {
        run(away ? 'inbox' : 'archive', {}, chosen.length ? chosen : some);
      } else if ((k === '#' || k === 'Delete') && some.length) {
        run(a.view === 'trash' ? 'delete' : 'trash', {}, chosen.length ? chosen : some);
      } else if (k === '!' && some.length) {
        run('spam', {}, chosen.length ? chosen : some);
      } else if (k === 's' && some.length) {
        run(some.every(x => x.starred) ? 'unstar' : 'star', {}, chosen.length ? chosen : some);
      } else if (k === 'I' && some.length) {
        run('read', {}, chosen.length ? chosen : some);
      } else if (k === 'U' && some.length) {
        run('unread', {}, chosen.length ? chosen : some);
      } else if (k === 'Escape' && picked.size) {
        setPicked(new Set());
      } else {
        took = false;
      }
    }
    if (took) {
      e.preventDefault();
      e.stopImmediatePropagation();
    }
  };
  useEffect(() => {
    let f = (e: KeyboardEvent) => press.current(e);
    window.addEventListener('keydown', f, true);
    return () => window.removeEventListener('keydown', f, true);
  }, []);

  if (accounts.data && !list.length && box.data && !total && !a.q && a.view === 'inbox') {
    return (
      <div className="fu-mailstart">
        <h1 className="fu-sr-only">Email</h1>
        <Empty title="Bring your email here">Read it, answer it and file what matters, all in Fusion. Your email stays on this computer and with your provider.</Empty>
        <button type="button" className="fu-btn fu-primary" onClick={() => navigate('/capture/email')}>Add your email account</button>
      </div>
    );
  }

  let b = boxes.data;
  let counts: Partial<Record<View, number>> = b ? {inbox: b.unread.primary, snoozed: 0, drafts: b.drafts + b.unsent} : {};
  let own = (b?.folders || []).filter(f => !f.role && f.messages !== null && (!a.account || f.account === a.account));
  let label = a.q ? 'Search' : a.view === 'folder' ? own.find(f => f.name === a.folder)?.shown || 'Folder' : VIEWS.find(v => v.id === a.view)?.label || 'Email';
  let empty = VIEWS.find(v => v.id === a.view)?.empty || ['Nothing in this folder', ''];
  let away = a.view === 'trash' || a.view === 'spam';
  let whole = chosen.length > 0 && chosen.length === rows.length;
  let partial = list.filter(x => x.enabled && x.has_secret && !x.whole);
  let away2 = own.concat(b?.folders.filter(f => f.role === 'inbox') || []).filter(f => !a.account || f.account === a.account);
  let toFolders = list.length > 1 && !a.account && new Set(chosen.map(r => r.account)).size !== 1 ? [] : away2.filter(f => !chosen[0] || f.account === chosen[0].account);
  let shownDrafts = a.view === 'drafts' && !a.q ? drafts.data?.drafts || [] : [];

  return (
    <div className="fu-mail" data-phone={phone || undefined} data-side={side || undefined} data-open={a.id ? true : undefined}>
      <h1 className="fu-sr-only">{a.id ? 'Email' : `Email: ${label}`}</h1>
      {phone && side && <div className="fu-mailveil" onClick={() => setSide(false)} />}
      <nav className="fu-mailside" aria-label="Mail folders" hidden={phone && !side} onKeyDown={e => e.key === 'Escape' && phone && setSide(false)}>
        <button type="button" className="fu-mailnew" onClick={() => { begin({mode: 'new'}); setSide(false); }}><Line name="pen" size={20} />Write</button>
        {list.length > 1 && (
          <select aria-label="Which account" value={a.account} onChange={e => go(a.view === 'folder' ? 'inbox' : a.view, {account: e.target.value})}>
            <option value="">All accounts</option>
            {list.map(x => <option key={x.id} value={x.id}>{x.user}</option>)}
          </select>
        )}
        <ul>
          {VIEWS.map(v => (
            <Place key={v.id} icon={v.icon} label={v.label} n={counts[v.id]} bold={v.id === 'inbox'} on={a.view === v.id && !a.q} href={`/inbox${qs({view: v.id === 'inbox' ? null : v.id, account: a.account})}`} onOpen={() => setSide(false)} />
          ))}
        </ul>
        {!!b?.searches.length && (
          <>
            <h2>Searches</h2>
            <ul>
              {b.searches.map(s => <Place key={s.id} icon="search" label={s.name} n={s.unread} bold on={a.q === s.q} href={`/inbox${qs({q: s.q, account: a.account})}`} onOpen={() => setSide(false)} />)}
            </ul>
          </>
        )}
        {own.length > 0 && (
          <>
            <h2>Folders</h2>
            <ul>
              {own.map(f => (
                <Place key={f.account + f.name} icon="folder" label={f.shown} n={f.unread} bold on={a.view === 'folder' && a.folder === f.name && (!a.account || a.account === f.account)}
                  href={`/inbox${qs({view: 'folder', folder: f.name, account: f.account})}`} onOpen={() => setSide(false)} />
              ))}
            </ul>
          </>
        )}
        <div className="fu-mailfoot">
          <Coming folders={b?.folders || []} waiting={b?.to_tell || 0} />
          <button type="button" onClick={() => { setMine({}); setSide(false); }}><Line name="automate" size={18} />Rules and templates</button>
          <a href="/capture/email" onClick={e => { e.preventDefault(); navigate('/capture/email'); }}><Line name="settings" size={18} />Accounts and signature</a>
          {!phone && <button type="button" onClick={() => setKeys(true)}><Line name="bolt" size={18} />Keys</button>}
        </div>
      </nav>

      <div className="fu-mailmain">
        <div className="fu-maillistside" hidden={!!a.id}>
          <form role="search" className="fu-mailsearch" onSubmit={e => {
            e.preventDefault();
            setSigns(false);
            search.current?.blur();
            setParams({q: q.trim() || null, page: null, id: null, show: null});
          }}>
            {phone && <Tap icon="more" label="Folders" onPress={() => setSide(true)} />}
            <div>
              <Line name="search" size={20} />
              <input ref={search} type="search" value={q} aria-label="Search your email" placeholder={phone ? 'Search email' : 'Search email: words, or from:, has:attachment, before:'} autoComplete="off"
                onChange={e => { setQ(e.target.value); if (!e.target.value && a.q) { setParams({q: null, page: null}); } }} onKeyDown={e => e.key === 'Escape' && search.current?.blur()} />
              <button type="button" className="fu-mailtap" aria-label="What a search can say" title="What a search can say" aria-expanded={signs} onClick={() => setSigns(!signs)}><Line name="tune" size={20} /></button>
              {signs && (
                <div className="fu-mailsigns">
                  {SIGNS.map(([s, what]) => <button key={s} type="button" onClick={() => {
                    setQ(x => `${x.trim()} ${s}`.trim());
                    setSigns(false);
                    search.current?.focus();
                  }}><code>{s}</code><span>{what}</span></button>)}
                </div>
              )}
            </div>
          </form>
          {partial.length > 0 && <WholeMailbox accounts={partial} onDone={() => { accounts.reload(); reload(); }} />}
          {!!b?.unsent && a.view !== 'drafts' && <p className="fu-mailnote" role="status"><span>{b.unsent === 1 ? 'An email didn’t go.' : `${b.unsent} emails didn’t go.`}</span><button type="button" className="fu-link" onClick={() => go('drafts')}>See why</button></p>}
          {!!b?.refused.length && <p className="fu-mailnote" role="status"><span>{`Your provider didn’t take a change: ${b.refused[0]}`}</span></p>}

          <div className="fu-mailbar" role="toolbar" aria-label={chosen.length ? 'What’s selected' : 'The list'}>
            {rows.length > 0 && (
              <label className="fu-mailpick" title={whole ? 'Select none' : 'Select all on this page'}>
                <input type="checkbox" aria-label={whole ? 'Select none' : 'Select all on this page'} checked={whole} ref={x => { if (x) { x.indeterminate = chosen.length > 0 && !whole; } }}
                  onChange={() => { setEvery(false); setPicked(whole || chosen.length ? new Set() : new Set(rows.map(r => r.thread))); }} />
              </label>
            )}
            {chosen.length > 0 ? (
              <>
                {away ? <Tap icon="inbox" label="Move to the inbox" hint="e" onPress={() => run('inbox')} /> : <Tap icon="archive" label="Archive" hint="e" onPress={() => run('archive')} />}
                {a.view !== 'spam' && <Tap icon="spam" label="It’s spam" hint="!" onPress={() => run('spam')} />}
                <Tap icon="bin" label={a.view === 'trash' ? 'Delete for good' : 'Move to the bin'} hint="#" onPress={() => run(a.view === 'trash' ? 'delete' : 'trash')} />
                <Tap icon={chosen.some(r => r.unread) ? 'mail' : 'unread'} label={chosen.some(r => r.unread) ? 'Mark as read' : 'Mark as unread'} onPress={() => run(chosen.some(r => r.unread) ? 'read' : 'unread')} />
                {!away && !every && <When icon="clock" label="Snooze" start onPick={t => run('snooze', {until: t.getTime() / 1000})} back={a.view === 'snoozed' ? () => run('unsnooze') : undefined} />}
                {toFolders.length > 0 && <Menu icon="folder" label="Move to a folder" start choices={toFolders.map(f => ({id: f.name, label: f.role ? 'Inbox' : f.shown, icon: f.role ? 'inbox' : 'folder', onPick: () => run('move', {to: f.name})}))} />}
                <span className="fu-mailcount" role="status">{every ? `All ${total} selected` : `${chosen.length} selected`}</span>
              </>
            ) : (
              <>
                <Tap icon="refresh" label="Look for new email" onPress={() => { list.filter(x => x.enabled && x.has_secret).forEach(x => post(`/api/mail/accounts/${x.id}/look`).catch(() => {})); reload(); }} />
                {tabs ? (
                  <div role="group" aria-label="Which email" className="fu-mailtabs">
                    <button type="button" aria-pressed={a.tab === 'primary'} onClick={() => setParams({tab: null, page: null})}>Primary</button>
                    <button type="button" aria-pressed={a.tab === 'mailings'} onClick={() => setParams({tab: 'mailings', page: null})}>Mailings{!!b?.unread.mailings && <small>{b.unread.mailings}</small>}</button>
                  </div>
                ) : <strong>{label}</strong>}
                {a.q && !b?.searches.some(s => s.q === a.q) && <button type="button" className="fu-link fu-mailkeep" onClick={() => keep('searches', {name: a.q, q: a.q}).then(() => { boxes.reload(); ToastQueue.neutral('Kept beside your folders. Rename it in Rules and templates.', {timeout: 5000}); }, oops)}>Save this search</button>}
                {a.q && <button type="button" className="fu-link fu-mailkeep" onClick={() => setMine({rule: {q: a.q}})}>Make a rule</button>}
              </>
            )}
            <span className="fu-mailend">
              {total > 0 && <span className="fu-mailcount">{`${a.page * PER + 1}–${Math.min(total, a.page * PER + rows.length)} of ${total.toLocaleString()}`}</span>}
              {total > PER && <><Tap icon="prev" label="Newer" disabled={!a.page} onPress={() => setParams({page: a.page > 1 ? String(a.page - 1) : null})} />
                <Tap icon="next" label="Older" disabled={(a.page + 1) * PER >= total} onPress={() => setParams({page: String(a.page + 1)})} /></>}
            </span>
          </div>
          {whole && total > rows.length && !every && <p className="fu-mailnote"><span>{`The ${plural(rows.length, 'conversation')} on this page are selected.`}</span><button type="button" className="fu-link" onClick={() => setEvery(true)}>{`Select all ${total.toLocaleString()}`}</button></p>}

          <div ref={scroll} className="fu-mailrows" aria-busy={box.loading}>
            <ErrorNote error={box.error} onRetry={box.reload} />
            {shownDrafts.length > 0 && <Drafts drafts={shownDrafts} onOpen={d => begin({id: d.id})} onDelete={d => post(`/api/mail/drafts/${d.id}/unsend`).catch(() => {}).then(() => fetch(`/api/mail/drafts/${d.id}`, {method: 'DELETE', headers: {'X-Fusion': '1'}})).then(reload, oops)} />}
            {!box.data || old ? !box.error && <Loading label="Looking" /> : rows.length ? (
              <Conversations rows={rows} view={a.view} picked={picked} at={at} href={href} onOpen={open} onPick={pick} onAct={onAct} onSnooze={onSnooze} />
            ) : !shownDrafts.length && (
              <Empty title={a.q ? 'No email matches' : tabs && a.tab === 'mailings' ? 'No mailings' : empty[0]}>
                {a.q ? 'Try fewer words, or look in spam and the bin too.' : tabs && a.tab === 'mailings' ? 'Newsletters and what machines send show here, out of your way.' : empty[1]}
                {a.q && a.view !== 'anywhere' && <><br /><button type="button" className="fu-link" onClick={() => setParams({view: 'anywhere'})}>Look everywhere</button></>}
              </Empty>
            )}
          </div>
          {phone && !chosen.length && <button type="button" className="fu-mailfab" aria-label="Write an email" onClick={() => begin({mode: 'new'})}><Line name="pen" size={24} /></button>}
        </div>
        {a.id > 0 && (
          <Conversation key={a.id} id={a.id} view={a.view} folders={b?.folders || []} me={me} onBack={back} onStep={step} onBegin={begin} onChange={reload} onRule={r => setMine(r.q ? {rule: r} : {})}
            onDone={() => { spot.current = Math.max(0, spot.current); back(); }} newer={here > 0} older={here >= 0 && here < rows.length - 1} />
        )}
      </div>

      <div className="fu-maildock">
        {writing.map(w => (
          <Compose key={w.key} begin={w.begin} accounts={list} onChange={reload} onClose={() => setWriting(x => x.filter(y => y.key !== w.key))} onAgain={id => begin({id})} />
        ))}
      </div>
      {keys && <Keys onClose={() => setKeys(false)} />}
      {mine && <Mine begin={mine.rule} folders={[...new Set((b?.folders || []).filter(f => !f.role).map(f => f.name))]} onClose={() => setMine(null)} onChange={reload} />}
    </div>
  );
}

function Place({icon, label, n, bold, on, href, onOpen}: {icon: Parameters<typeof Line>[0]['name']; label: string; n?: number; bold?: boolean; on: boolean; href: string; onOpen: () => void}) {
  return (
    <li>
      <a href={href} aria-current={on ? 'page' : undefined} data-new={(bold && !!n) || undefined} onClick={e => {
        if (!e.metaKey && !e.ctrlKey && !e.shiftKey) {
          e.preventDefault();
          onOpen();
          navigate(href);
        }
      }}><Line name={icon} size={20} /><span>{label}</span>{!!n && <small>{n.toLocaleString()}</small>}</a>
    </li>
  );
}

/** What's still on its way from the provider, or to it. */
function Coming({folders, waiting}: {folders: Folder[]; waiting: number}) {
  let left = folders.reduce((s, f) => s + f.waiting, 0);
  return left > 0 ? <p role="status">{`${plural(left, 'older email')} still coming in`}</p> : waiting > 5 ? <p role="status">{`Telling your provider about ${plural(waiting, 'change')}`}</p> : null;
}

const LATER = 'fusion.mail.whole';
/** An account from before Fusion was a whole mail app has only what it took for the library. */
function WholeMailbox({accounts, onDone}: {accounts: MailAccount[]; onDone: () => void}) {
  let [hidden, setHidden] = useState(() => {
    try {
      return localStorage.getItem(LATER) === '1';
    } catch {
      return false;
    }
  });
  let [busy, setBusy] = useState(false);
  if (hidden) {
    return null;
  }
  return (
    <div className="fu-mailoffer">
      <div>
        <b>Use Fusion for all your email</b>
        <span>{`Bring in every folder of ${accounts.length === 1 ? accounts[0].user : 'your accounts'}. What you read, archive or delete here then happens there too.`}</span>
      </div>
      <button type="button" className="fu-btn fu-primary fu-sm" disabled={busy} onClick={async () => {
        setBusy(true);
        try {
          for (let x of accounts) {
            await put(`/api/mail/accounts/${x.id}`, {whole: true});
          }
          onDone();
        } catch (e) {
          oops(e);
        } finally {
          setBusy(false);
        }
      }}>Bring it all in</button>
      <button type="button" className="fu-btn fu-sm" onClick={() => {
        setHidden(true);
        try {
          localStorage.setItem(LATER, '1');
        } catch { /* it's offered again next time */ }
      }}>Not now</button>
    </div>
  );
}

