// /feeds - what the sites and podcasts you follow wrote (ADR-206), as a mail app shows email: the sites on the left, what's
// new beside them, one post opened in the list's place. A star keeps a post in the library.
import {useCallback, useEffect, useMemo, useRef, useState} from 'react';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post, qs, useApi} from '../api';
import {ChangeDialog, FollowDialog} from '../capture/feeds';
import {Empty, ErrorNote, Loading} from '../components/Page';
import {useEvents} from '../events';
import {ago, dateTime, plural} from '../format';
import {Tap} from '../mail/bits';
import {short} from '../mail/model';
import '../mail/mail.css';
import {navigate, setParams, useLocation} from '../router';
import {countsChanged} from '../shell/counts';
import {Line, LineIcon} from '../shell/icons';
import {PHONE, useMedia} from '../shell/Shell';
import {Followed, Following, grouped, mark, oops, Post, Posts} from './model';
import {Reader} from './Reader';
import './feeds.css';

const PER = 50;
const MOST = 1000;

export default function FeedsPage() {
  let {params} = useLocation();
  let a = {
    feed: params.get('feed') || '', group: params.get('group') || '', q: params.get('q') || '', post: Number(params.get('post')) || 0,
    show: (['all', 'starred'].includes(params.get('show') || '') ? params.get('show') : params.get('q') ? 'all' : 'unread') as 'all' | 'starred' | 'unread'
  };
  let phone = useMedia(PHONE);
  let feeds = useApi<Following>('/api/feeds');
  let where = {feed: a.feed, group: a.group, show: a.show, q: a.q};
  let place = JSON.stringify(where);
  let [most, setMost] = useState({place, n: PER});
  let limit = most.place === place ? most.n : PER;
  let list = useApi<Posts>(`/api/feeds/posts${qs({...where, limit})}`);
  let posts = list.data?.posts || [];
  // (a link to one post, from the briefing: it needn't be in the list)
  let listed = posts.find(p => p.id === a.post);
  let alone = useApi<Posts>(a.post && !listed && list.data ? `/api/feeds/posts?id=${a.post}` : null);
  let opened = a.post ? listed || alone.data?.posts.find(p => p.id === a.post) : undefined;
  let [at, setAt] = useState(-1);
  let [side, setSide] = useState(false);
  let [q, setQ] = useState(a.q);
  let [dialog, setDialog] = useState<'follow' | Followed | null>(null);
  let [looking, setLooking] = useState(false);
  let search = useRef<HTMLInputElement>(null);
  let scroll = useRef<HTMLDivElement>(null);

  // while a post is open the list stays as it was, so the next one is still the next one
  let reading = useRef(false);
  reading.current = !!a.post;
  let stale = useRef(false);
  let reload = useCallback(() => {
    feeds.reload();
    countsChanged();
    if (reading.current) {
      stale.current = true;
    } else {
      list.reload();
    }
  }, [feeds.reload, list.reload]);
  let soon = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEvents(ev => {
    if (ev.type === 'feeds.changed' && !soon.current) {
      soon.current = setTimeout(() => {
        soon.current = null;
        reload();
      }, 500);
    }
  });
  useEffect(() => () => {
    if (soon.current) {
      clearTimeout(soon.current);
      soon.current = null;
    }
  }, []);
  useEffect(() => {
    if (!a.post && stale.current) {
      stale.current = false;
      list.reload();
    }
  }, [a.post]);  // eslint-disable-line react-hooks/exhaustive-deps
  useEffect(() => {
    setAt(-1);
    setQ(a.q);
    setSide(false);
    scroll.current?.scrollTo({top: 0});
  }, [place]);  // eslint-disable-line react-hooks/exhaustive-deps

  // it shows at once; the server is asked behind it
  let put = useCallback((id: number, how: Partial<Post>) => {
    let set = (d?: Posts) => d && {...d, posts: d.posts.map(p => (p.id === id ? {...p, ...how} : p))};
    list.setData(set);
    alone.setData(set);
  }, [list.setData, alone.setData]);
  let change = useCallback((p: Post, how: {read?: boolean; starred?: boolean}) => {
    put(p.id, how);
    if (how.read != null && how.read !== p.read) {
      let by = how.read ? -1 : 1;
      feeds.setData(d => d && {...d, unread: d.unread + by, feeds: d.feeds.map(f => (f.id === p.feed ? {...f, unread: f.unread + by} : f))});
    }
    mark([p.id], how).catch(e => {
      put(p.id, {read: p.read, starred: p.starred});
      feeds.reload();
      oops(e);
    });
  }, [put, feeds.setData, feeds.reload]);

  // opening one is reading it, once: marking it unread again leaves it so
  let seen = useRef(0);
  useEffect(() => {
    if (opened && seen.current !== opened.id) {
      seen.current = opened.id;
      if (!opened.read) {
        change(opened, {read: true});
      }
    } else if (!a.post) {
      seen.current = 0;
    }
  }, [opened, a.post, change]);

  let href = useCallback((p: Post) => {
    let u = new URLSearchParams(window.location.search);
    u.set('post', String(p.id));
    return `/feeds?${u}`;
  }, []);
  let here = opened ? posts.findIndex(p => p.id === opened!.id) : -1;
  let step = (by: 1 | -1) => {
    let p = posts[here + by];
    if (p) {
      setAt(here + by);
      navigate(href(p), {replace: true, keepScroll: true});
    }
  };
  let back = () => {
    if (here >= 0) {
      setAt(here);
    }
    setParams({post: null});
  };
  let everything = async () => {
    try {
      let r = await post<{marked: number; at: number}>('/api/feeds/posts', {all: true, read: true, ...where, until: list.data?.newest});
      reload();
      if (r.marked) {
        ToastQueue.positive(`${plural(r.marked, 'post')} marked as read`, {
          timeout: 8000, actionLabel: 'Undo', shouldCloseOnAction: true,
          onAction: () => void post('/api/feeds/posts', {all: true, read: false, read_at: r.at}).then(reload, oops)
        });
      }
    } catch (e) {
      oops(e);
    }
  };
  let look = async () => {
    setLooking(true);
    try {
      let r = await post<{taken: number}>('/api/feeds/check', a.feed ? {id: a.feed} : {});
      ToastQueue.positive(r.taken ? `${plural(r.taken, 'new post')}` : 'Nothing new', {timeout: 4000});
      reload();
    } catch (e) {
      oops(e);
    } finally {
      setLooking(false);
    }
  };

  let press = useRef<(e: KeyboardEvent) => void>(() => {});
  press.current = e => {
    let el = e.target as HTMLElement;
    if (e.metaKey || e.ctrlKey || e.altKey || e.isComposing || ['INPUT', 'TEXTAREA', 'SELECT'].includes(el.tagName) || el.isContentEditable || el.closest('[role=dialog], [role=menu], dialog')) {
      return;
    }
    let k = e.key;
    let p = opened || posts[at];
    let took = true;
    if (k === '/') {
      if (a.post) {
        back();
      }
      requestAnimationFrame(() => search.current?.focus());
    } else if ((k === 'j' || k === 'k') && opened) {
      step(k === 'j' ? 1 : -1);
    } else if (k === 'j' || k === 'k') {
      let to = Math.max(0, Math.min(posts.length - 1, at + (k === 'j' ? 1 : -1)));
      setAt(to);
      document.getElementById(`fu-post-${posts[to]?.id}`)?.focus();
    } else if ((k === 'u' || k === 'Escape') && a.post) {
      back();
    } else if (k === 'o' && p && !opened) {
      navigate(href(p), {keepScroll: true});
    } else if (k === 's' && p) {
      change(p, {starred: !p.starred});
    } else if (k === 'm' && p) {
      change(p, {read: !p.read});
    } else if (k === 'v' && p?.link) {
      window.open(p.link, '_blank', 'noreferrer');
    } else if (k === 'A' && !a.post && a.show !== 'starred') {
      void everything();
    } else {
      took = false;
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

  let all = useMemo(() => feeds.data?.feeds || [], [feeds.data]);
  let sorted = useMemo(() => grouped(all), [all]);
  let feed = all.find(f => f.id === a.feed);
  let dialogs = (
    <DialogContainer onDismiss={() => setDialog(null)}>
      {dialog === 'follow' ? <FollowDialog groups={sorted.groups.map(g => g[0])} onDone={reload} /> : dialog ? (
        <ChangeDialog key={dialog.id} f={dialog} groups={sorted.groups.map(g => g[0])} onDone={gone => {
          reload();
          if (gone && a.feed) {
            navigate('/feeds');
          }
        }} />
      ) : null}
    </DialogContainer>
  );
  if (feeds.data && !all.length && !feeds.data.starred) {
    return (
      <div className="fu-mailstart">
        <h1 className="fu-sr-only">Feeds</h1>
        <Empty title="Follow the sites you like">Blogs, news, podcasts, YouTube channels: what’s new on them comes here by itself, with no ads around it and nobody told what you read.</Empty>
        <button type="button" className="fu-btn fu-primary" onClick={() => setDialog('follow')}>Follow a site</button>
        {dialogs}
      </div>
    );
  }

  let label = a.q ? 'Search' : a.show === 'starred' ? 'Starred' : feed?.title || a.group || 'All sites';
  let to = (more: {feed?: string; group?: string; show?: string}) => `/feeds${qs({show: a.show === 'all' && !a.q ? 'all' : null, ...more})}`;
  let left = (list.data?.total || 0) - posts.length;
  let unread = a.feed ? feed?.unread : a.group ? all.filter(f => f.group === a.group).reduce((s, f) => s + f.unread, 0) : feeds.data?.unread;
  let shut = () => setSide(false);

  return (
    <div className="fu-mail fu-feeds" data-phone={phone || undefined} data-open={a.post ? true : undefined}>
      {!opened && <h1 className="fu-sr-only">{`Feeds: ${label}`}</h1>}
      {phone && side && <div className="fu-mailveil" onClick={shut} />}
      <nav className="fu-mailside" aria-label="What you follow" hidden={phone && !side} onKeyDown={e => e.key === 'Escape' && phone && shut()}>
        <button type="button" className="fu-mailnew" onClick={() => { shut(); setDialog('follow'); }}><Line name="add" size={20} />Follow</button>
        <ul>
          <Place icon="feed" label="All sites" n={feeds.data?.unread} on={!a.feed && !a.group && a.show !== 'starred' && !a.q} href={to({})} onOpen={shut} />
          <Place icon="star" label="Starred" n={feeds.data?.starred} quiet on={a.show === 'starred' && !a.q} href="/feeds?show=starred" onOpen={shut} />
        </ul>
        {sorted.groups.map(([g, of]) => (
          <section key={g} aria-label={g}>
            <ul>
              <Place icon="folder" label={g} n={of.reduce((s, f) => s + f.unread, 0)} on={a.group === g && !a.q} href={to({group: g})} onOpen={shut} />
              {of.map(f => <Site key={f.id} f={f} under on={a.feed === f.id && !a.q} href={to({feed: f.id})} onOpen={shut} />)}
            </ul>
          </section>
        ))}
        {sorted.loose.length > 0 && (
          <>
            {sorted.groups.length > 0 && <h2>In no group</h2>}
            <ul>{sorted.loose.map(f => <Site key={f.id} f={f} on={a.feed === f.id && !a.q} href={to({feed: f.id})} onOpen={shut} />)}</ul>
          </>
        )}
        {all.length > 0 && <div className="fu-mailfoot"><a href="/api/feeds/export" download><Line name="download" size={18} />Save your list (OPML)</a></div>}
      </nav>

      <div className="fu-mailmain">
        <div className="fu-maillistside" hidden={!!a.post}>
          <form role="search" className="fu-mailsearch" onSubmit={e => {
            e.preventDefault();
            search.current?.blur();
            setParams({q: q.trim() || null, show: null, post: null});
          }}>
            {phone && <Tap icon="more" label="What you follow" onPress={() => setSide(true)} />}
            <div>
              <Line name="search" size={20} />
              <input ref={search} type="search" value={q} aria-label="Search your feeds" placeholder="Search your feeds" autoComplete="off"
                onChange={e => { setQ(e.target.value); if (!e.target.value && a.q) { setParams({q: null}); } }} onKeyDown={e => e.key === 'Escape' && search.current?.blur()} />
            </div>
          </form>
          {feed?.error && <p className="fu-mailnote" role="status"><span>{`${feed.title} couldn’t be read: ${feed.error}`}</span></p>}
          {feed && !feed.on && <p className="fu-mailnote" role="status"><span>This one is turned off, so nothing new comes.</span><button type="button" className="fu-link" onClick={() => setDialog(feed!)}>Change it</button></p>}
          <div className="fu-mailbar" role="toolbar" aria-label="The list">
            <Tap icon="refresh" label={looking ? 'Looking' : 'Look for new posts'} disabled={looking} onPress={look} />
            {a.show === 'starred' || a.q ? <strong>{label}</strong> : (
              <div role="group" aria-label="Which posts" className="fu-mailtabs">
                <button type="button" aria-pressed={a.show === 'unread'} onClick={() => setParams({show: null})}>New{!!unread && <small>{unread.toLocaleString()}</small>}</button>
                <button type="button" aria-pressed={a.show === 'all'} onClick={() => setParams({show: 'all'})}>All</button>
              </div>
            )}
            <span className="fu-mailend">
              {feed && <Tap icon="settings" label={`Change ${feed.title}`} onPress={() => setDialog(feed!)} />}
              {!!unread && a.show !== 'starred' && !a.q && <Tap icon="check" label="Mark all as read" hint="Shift A" onPress={everything}>{phone ? null : 'Mark all as read'}</Tap>}
            </span>
          </div>
          <div ref={scroll} className="fu-mailrows" aria-busy={list.loading}>
            <ErrorNote error={list.error || feeds.error} onRetry={reload} />
            {!list.data ? !list.error && <Loading label="Looking" /> : posts.length ? (
              <>
                <ul className="fu-maillist" aria-label="Posts, newest first">
                  {posts.map((p, i) => (
                    <li key={p.id} data-unread={!p.read || undefined} data-at={i === at || undefined}>
                      <Tap icon="star" label={p.starred ? `Take the star off ${p.title}` : `Star ${p.title}`} pressed={p.starred} filled={p.starred} onPress={() => change(p, {starred: !p.starred})} />
                      <a id={`fu-post-${p.id}`} className="fu-mailopen" href={href(p)} onClick={e => {
                        if (!e.metaKey && !e.ctrlKey && !e.shiftKey && !e.button) {
                          e.preventDefault();
                          setAt(i);
                          navigate(href(p), {keepScroll: true});
                        }
                      }}>
                        <span className="fu-mailfrom">{!p.read && <span className="fu-sr-only">New. </span>}<span data-new={!p.read || undefined}>{p.site}</span></span>
                        <span className="fu-mailline"><b>{p.title}</b>{p.snippet && p.snippet !== p.title && <span className="fu-mailsnip">{p.snippet}</span>}</span>
                        <span className="fu-maildate" title={dateTime(p.dated)}>{p.episode && <><Line name={p.episode === 'video' ? 'video' : 'mic'} size={16} /><span className="fu-sr-only">{p.episode === 'video' ? 'Video. ' : 'Episode. '}</span></>}{short(p.dated)}</span>
                      </a>
                      <span className="fu-mailhover"><Tap icon={p.read ? 'unread' : 'mail'} label={p.read ? 'Mark as unread' : 'Mark as read'} onPress={() => change(p, {read: !p.read})} /></span>
                    </li>
                  ))}
                </ul>
                {left > 0 && limit < MOST && <button type="button" className="fu-btn fu-feedmore" disabled={list.loading} onClick={() => setMost({place, n: Math.min(MOST, limit + PER)})}>{`Show more (${left.toLocaleString()} left)`}</button>}
              </>
            ) : a.q ? <Empty title="No post matches">Try fewer words. This looks in titles, first lines and names; Search in the bar looks inside the posts kept in your library.</Empty>
              : a.show === 'starred' ? <Empty title="Nothing starred yet">Star a post to find it here again. It’s kept in your library too, even when the site takes it down.</Empty>
                : a.show === 'unread' ? (
                  <Empty title="You’ve read it all">
                    {feed ? (feed.checked ? `Last looked ${ago(feed.checked)}.` : 'Its first posts are on their way.') : 'New posts come in by themselves.'}
                    <br /><button type="button" className="fu-link" onClick={() => setParams({show: 'all'})}>See all posts</button>
                  </Empty>
                ) : <Empty title="No posts yet">{feed && !feed.checked ? 'Its first posts are on their way.' : 'What’s written from now on comes here.'}</Empty>}
          </div>
        </div>
        {opened ? (
          <Reader key={opened.id} p={opened} onBack={back} onStep={step} newer={here > 0} older={here >= 0 && here < posts.length - 1}
            onStar={() => change(opened!, {starred: !opened!.starred})} onRead={read => change(opened!, {read})} onChange={p => put(p.id, p)} />
        ) : a.post > 0 && (alone.data && !alone.loading ? <Empty title="That post isn’t here any more"><button type="button" className="fu-link" onClick={back}>Back to the list</button></Empty> : <Loading label="Opening it" />)}
      </div>
      {dialogs}
    </div>
  );
}

function Site({f, ...rest}: {f: Followed; on: boolean; under?: boolean; href: string; onOpen: () => void}) {
  return <Place icon={!f.on ? 'pause' : f.error ? 'important' : 'dot'} label={f.title} n={f.unread} title={f.error || undefined} {...rest} />;
}

function Place({icon, label, n, quiet, on, under, title, href, onOpen}: {
  icon: LineIcon | 'dot'; label: string; n?: number; quiet?: boolean; on: boolean; under?: boolean; title?: string; href: string; onOpen: () => void;
}) {
  return (
    <li data-under={under || undefined}>
      <a href={href} title={title} aria-current={on ? 'page' : undefined} data-new={(!quiet && !!n) || undefined} onClick={e => {
        if (!e.metaKey && !e.ctrlKey && !e.shiftKey) {
          e.preventDefault();
          onOpen();
          navigate(href);
        }
      }}>{icon === 'dot' ? <i aria-hidden="true">{([...label.trim()][0] || '?').toUpperCase()}</i> : <Line name={icon} size={20} />}<span>{label}</span>{!!n && <small>{n.toLocaleString()}</small>}</a>
    </li>
  );
}
