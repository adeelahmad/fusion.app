// /review - To review: everything waiting on you, from every part of the app, each answered on its row.
import {ReactNode, useEffect, useMemo, useRef, useState} from 'react';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {ComboBox, ComboBoxItem} from '@react-spectrum/s2/ComboBox';
import {Content, Dialog, DialogContainer, Heading} from '@react-spectrum/s2/Dialog';
import {SearchField} from '@react-spectrum/s2/SearchField';
import {Switch} from '@react-spectrum/s2/Switch';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {api, post, useApi} from '../api';
import {plural} from '../format';
import {Loading} from '../components/Page';
import {fileInto} from '../pages/HomesPage';
import {classify} from '../pages/KindsPage';
import {Crop} from '../found/Crop';
import '../found/found.css';
import {FoundSettings, OLDER, settled, Settled, undo as undoFound} from '../found/model';
import {PaperForm} from '../people/PaperCard';
import {file as filePaper, fileAll, filedAs, whose} from '../people/paperwork';
import {usePlayer} from '../player';
import {navigate, useLocation} from '../router';
import {go} from '../shell/Shell';
import {Line} from '../shell/icons';
import {Btn} from '../ui/fusion';
import '../place/place.css';
import {Item, Part, PARTS, Review, useReview} from './model';
import './review.css';

const oops = (e: unknown) => {
  ToastQueue.negative(e instanceof Error ? e.message : String(e));
};

/** Said after an answer, with Undo where it can be taken back. */
function said(text: string, undo?: () => Promise<unknown>, after?: () => void) {
  ToastQueue.positive(text, undo ? {
    timeout: 6000, actionLabel: 'Undo', shouldCloseOnAction: true,
    onAction: () => {
      undo().then(() => after?.(), oops);
    }
  } : {timeout: 4000});
}

function Lead({item}: {item: Item}) {
  let player = usePlayer();
  let [gone, setGone] = useState(false);
  if (item.ask.do === 'found' && item.image && !gone) {
    return <Crop src={item.image} box={item.box || null} size={128} alt="" onGone={() => setGone(true)} />;
  }
  if (item.image && !gone) {
    return <img className="fu-askpic" src={item.image} alt="" loading="lazy" onError={() => setGone(true)} />;
  }
  let p = item.play;
  if (!p) {
    return <span className="fu-rowicon" aria-hidden><Line name={item.icon} size={22} /></span>;
  }
  let on = player.track?.id === p.id && player.playing;
  let listen = () => {
    if (on) {
      player.pause();
    } else {
      player.play({id: p.id, name: p.name, duration: p.duration}, Math.max(0, p.at - 0.5));
    }
  };
  return (
    <button type="button" className="fu-rowplay" aria-label={`${on ? 'Pause' : 'Listen'}: ${item.question} ${item.detail}`} onClick={listen}>
      <Line name={on ? 'pause' : 'play'} size={22} />
    </button>
  );
}

type Asking = {item: Item; what: 'home' | 'kind' | 'paper' | 'other'} | {what: 'sure'};

/** Picks a name, a home or a kind; a name can be a new one. */
function Pick({title, label, options, free, hint, onPick}: {title: string; label: string; hint?: string; options: {id: number; name: string}[]; free?: boolean; onPick: (o: {id: number | null; name: string}) => Promise<void>}) {
  let [text, setText] = useState('');
  let [id, setId] = useState<number | null>(null);
  let [busy, setBusy] = useState(false);
  let picked = id != null ? options.find(o => o.id === id) : options.find(o => o.name.toLowerCase() === text.trim().toLowerCase());
  let ok = !!picked || (!!free && !!text.trim());
  return (
    <Dialog size="S">
      {({close}) => {
        let save = async () => {
          setBusy(true);
          await onPick(picked || {id: null, name: text.trim()});
          setBusy(false);
          close();
        };
        return (
          <>
            <Heading slot="title">{title}</Heading>
            <Content>
              <form onSubmit={e => {
                e.preventDefault();
                if (ok) {
                  save();
                }
              }}>
                <ComboBox label={label} autoFocus allowsCustomValue={free} inputValue={text} menuTrigger="focus" styles={style({width: 'full'})}
                  description={free ? hint || 'Pick someone you named before, or type a new name.' : undefined}
                  onInputChange={v => {
                    setText(v);
                    setId(null);
                  }}
                  onSelectionChange={k => {
                    let o = options.find(x => x.id === Number(k));
                    if (k != null && o) {
                      setId(o.id);
                      setText(o.name);
                    }
                  }}>
                  {options.map(o => <ComboBoxItem key={o.id} id={o.id}>{o.name}</ComboBoxItem>)}
                </ComboBox>
              </form>
            </Content>
            <ButtonGroup>
              <Button variant="secondary" onPress={close}>Cancel</Button>
              <Button variant="accent" isDisabled={!ok} isPending={busy} onPress={save}>Save</Button>
            </ButtonGroup>
          </>
        );
      }}
    </Dialog>
  );
}

function sure(d: Review) {
  return {homes: d.items.filter(i => i.ask.do === 'home').length, kinds: d.items.filter(i => i.ask.do === 'kind').length};
}

/** What's waiting, and how each thing is answered: for this page, and for the places that show their own part of it. */
function useAnswers(only?: Part) {
  let {data, reload} = useReview(only);
  let [done, setDone] = useState<Set<string>>(new Set());
  let [busy, setBusy] = useState<string | null>(null);
  let [asking, setAsking] = useState<Asking | null>(null);

  let left = useMemo(() => (data?.items || []).filter(i => !done.has(i.key)), [data, done]);
  let count = (p: Part) => Math.max(0, (data?.counts[p] || 0) - (data?.items || []).filter(i => i.part === p && done.has(i.key)).length);

  // answered: gone from the list at once, back if it's undone
  let hide = (key: string, on: boolean) => setDone(s => {
    let next = new Set(s);
    if (on) {
      next.add(key);
    } else {
      next.delete(key);
    }
    return next;
  });
  let act = async (item: Item, fn: () => Promise<unknown>, text: string, undo?: () => Promise<unknown>) => {
    setBusy(item.key);
    try {
      await fn();
      hide(item.key, true);
      said(text, undo, () => hide(item.key, false));
      if (!left.some(i => i !== item)) {
        reload();
      }
    } catch (e) {
      oops(e);
    } finally {
      setBusy(null);
    }
  };
  // one answer about what models found settles every find like it, so the message says how many
  let tell = async (item: Item, text: string, body: {answer: string; value?: string}) => {
    if (item.ask.do !== 'found') {
      return;
    }
    let q = item.ask.q;
    setBusy(item.key);
    try {
      let s = await post<Settled>(`/api/questions/${q.id}/answer`, {...body, find: q.clip.find, via: 'page'});
      hide(item.key, true);
      said(settled(text, s), () => undoFound(s), () => hide(item.key, false));
      reload();
    } catch (e) {
      oops(e);
    } finally {
      setBusy(null);
    }
  };

  let answers = (item: Item) => {
    let a = item.ask;
    let off = busy === item.key;
    let yes = (label: string, onPress: () => void) => <Btn key="y" primary disabled={off} label={`${label}: ${item.question} ${item.detail}`} onPress={onPress}>{label}</Btn>;
    let no = (label: string, onPress: () => void) => <Btn key={label} disabled={off} label={`${label}: ${item.question} ${item.detail}`} onPress={onPress}>{label}</Btn>;
    switch (a.do) {
      case 'home':
        return [yes(a.guess.name, () => file(item, a.guess)), no('Choose', () => setAsking({item, what: 'home'}))];
      case 'kind':
        return [yes('Yes', () => file(item, a.guess)), no('Choose', () => setAsking({item, what: 'kind'}))];
      case 'email':
        return [yes('Keep', () => act(item, () => post(`/api/mail/inbox/${a.id}/import`), 'Kept: it\'s in your library')),
          no('Leave out', () => act(item, () => post(`/api/mail/inbox/${a.id}/leave`), 'Left out of your library: it stays in Email',
            () => post(`/api/mail/inbox/${a.id}/leave`, {undo: true})))];
      case 'approval':
        return [yes('Approve', () => act(item, () => post(`/api/approvals/${a.id}/answer`, {approve: true}), 'Approved: it goes on')),
          no('Reject', () => act(item, () => post(`/api/approvals/${a.id}/answer`, {approve: false}), 'Rejected'))];
      case 'paper': {
        let p = a.paper;
        let who = whose(p);
        let back = () => post(`/api/papers/${p.ref}/state`, {state: 'waiting'});
        return [who.length ? yes('File it', () => act(item, () => filePaper(p), filedAs(p, who), back)) : yes('Say whose', () => setAsking({item, what: 'paper'})),
          no('Change', () => setAsking({item, what: 'paper'})),
          no('No', () => act(item, () => post(`/api/papers/${p.ref}/state`, {state: 'no'}), 'Left out: you won\'t be asked again', back))];
      }
      case 'expiry':
        return [yes('Got it', () => act(item, () => post(`/api/papers/${a.paper.ref}/state`, {seen: true}), 'It won\'t come up again until its dates change', () => post(`/api/papers/${a.paper.ref}/state`, {seen: false})))];
      case 'double': {
        let undo = () => post('/api/graph/duplicates/undo');
        return [yes('Merge', () => act(item, () => post(`/api/graph/duplicates/${a.a}/${a.b}`, {action: 'same', keep: a.keep}), `Merged into ${a.name}`, undo)),
          no('Not the same', () => act(item, () => post(`/api/graph/duplicates/${a.a}/${a.b}`, {action: 'different'}), 'Kept apart: you won\'t be asked again', undo))];
      }
      case 'found': {
        let {ask, guess, topic} = a.q;
        let later = no('Not sure', () => tell(item, 'Asked again later', {answer: 'unsure'}));
        let other = (label: string) => no(label, () => setAsking({item, what: 'other'}));
        if (guess == null) {
          return [yes('Type a name', () => setAsking({item, what: 'other'})), later];
        }
        if (ask === 'word') {
          return [yes('Yes', () => tell(item, 'Confirmed', {answer: 'yes'})), other('Another word'), later];
        }
        let words = ask === 'link' || ['facts', 'questions', 'descriptions', 'dates'].includes(topic);
        return [yes('Yes', () => tell(item, words ? 'Confirmed' : `Confirmed: ${guess}`, {answer: 'yes'})),
          no('No', () => tell(item, words ? 'Marked as wrong' : `Not ${guess}`, {answer: 'no'})),
          ...(words ? [] : [other(ask === 'person' ? 'Someone else' : 'Something else')]), later];
      }
      default:
        return [yes(a.label, () => navigate(item.href))];
    }
  };
  // (these say what they did themselves, with Undo; the list is read again after either)
  let file = async (item: Item, to: {id: number; name: string}) => {
    setBusy(item.key);
    if (item.ask.do === 'home') {
      await fileInto([item.ask.target], to, reload);
    } else if (item.ask.do === 'kind') {
      await classify([item.ask.target], to, reload);
    }
    setBusy(null);
  };
  let easy = data ? sure(data) : {homes: 0, kinds: 0};
  let everything = async () => {
    try {
      let [h, k] = await Promise.all([easy.homes ? post('/api/homes/suggestions', {limit: 500}) : null, easy.kinds ? post('/api/kinds/guesses', {limit: 500}) : null]);
      said(`${plural((h?.filed || 0) + (k?.classed?.length || 0), 'guess', 'guesses')} taken`);
    } catch (e) {
      oops(e);
    }
    reload();
  };
  let dialogs = (
    <DialogContainer onDismiss={() => setAsking(null)}>
      {asking?.what === 'sure' && (
        <AlertDialog variant="confirmation" title="Take every guess?" primaryActionLabel="Take them" cancelLabel="Cancel" onPrimaryAction={everything}>
          {`Fusion puts each thing it has a guess for in that ${[easy.homes && 'home', easy.kinds && 'kind'].filter(Boolean).join(' or ')}. You can change any of them later on its own page. Names, email, doubles and approvals still wait for you.`}
        </AlertDialog>
      )}
      {asking && asking.what === 'paper' && asking.item.ask.do === 'paper' && <PaperForm target={asking.item.ask.paper.ref} onDone={reload} />}
      {asking && asking.what === 'other' && asking.item.ask.do === 'found' && (asking.item.ask.q.topic === 'people' ? (
        <Pick title={asking.item.ask.q.ask === 'voice' ? asking.item.question : 'Who is this?'} label="Name" free options={(data?.people || []).map((name, id) => ({id, name}))}
          onPick={o => tell(asking.item, `It's ${o.name}`, {answer: 'other', value: o.name})} />
      ) : (
        <Pick title={asking.item.ask.q.ask === 'word' ? 'What did they say?' : 'What is it?'} label={asking.item.ask.q.ask === 'word' ? 'The word' : 'What it is'} free hint={asking.item.ask.q.ask === 'word' ? 'It’s put right wherever Fusion heard the same.' : asking.item.ask.q.ask === 'name' ? 'Pick what it is, or type the right name.' : 'Pick one Fusion knows, or type your own.'}
          options={asking.item.ask.q.others.map((name, id) => ({id, name}))} onPick={o => tell(asking.item, `It's ${o.name}`, {answer: 'other', value: o.name})} />
      ))}
      {asking && (asking.what === 'home' || asking.what === 'kind') && (
        <Pick title={asking.item.question} label={asking.what === 'home' ? 'Home' : 'Kind'} options={(asking.what === 'home' ? data?.homes : data?.kinds) || []}
          onPick={o => file(asking.item, {id: o.id!, name: o.name})} />
      )}
    </DialogContainer>
  );
  return {data, reload, left, count, answers, dialogs, easy, takeAll: () => setAsking({what: 'sure'})};
}

function Ask({item, children}: {item: Item; children: ReactNode}) {
  return (
    <li className="fu-ask" data-part={item.part}>
      <Lead item={item} />
      <div className="fu-askbody">
        <h2><a href={item.href} onClick={e => go(e, item.href)}>{item.question}</a></h2>
        <p>{item.detail}</p>
      </div>
      <div className="fu-askacts">{children}</div>
    </li>
  );
}

/** What waits in one part of the app, in the place it belongs to: the first few, each answered here. Nothing when
 * nothing waits. */
export function Waiting({part, title, most = 3, onAnswered}: {part: Part; title: string; most?: number; onAnswered?: () => void}) {
  let {left, count, answers, dialogs} = useAnswers(part);
  let mine = left.filter(i => i.part === part);
  let n = count(part);
  let before = useRef(mine.length);
  useEffect(() => {
    if (mine.length < before.current) {
      onAnswered?.();
    }
    before.current = mine.length;
  }, [mine.length]);
  let href = `/review?part=${part}`;
  return (
    <>
      {mine.length > 0 && (
        <section className="fu-waitcard fu-asks" aria-label={title}>
          <div className="fu-placelisthead"><h2>{title}</h2>{n > most && <a className="fu-link" href={href} onClick={e => go(e, href)}>{`All ${n.toLocaleString()}`}</a>}</div>
          <ul>{mine.slice(0, most).map(item => <Ask key={item.key} item={item}>{answers(item)}</Ask>)}</ul>
        </section>
      )}
      {dialogs}
    </>
  );
}

/** Above what models found: older files looked at too, and gender and feelings switched off. */
function FoundHead() {
  let {data: on, reload} = useApi<FoundSettings>('/api/questions/settings');
  let [busy, setBusy] = useState(false);
  let set = (change: Partial<FoundSettings>) => post('/api/questions/settings', change).then(reload, oops);
  let older = async () => {
    setBusy(true);
    try {
      // (a workflow switched off stays off)
      let {flows} = await api<{flows: {id: string; enabled: boolean}[]}>('/api/flows');
      for (let f of OLDER.filter(id => flows.some(x => x.id === id && x.enabled))) {
        await post(`/api/flows/${f}/runs`, {scope: {by: 'all'}, backfill: true});
      }
      ToastQueue.info('Looking at your older files in the background. Questions come up here as it goes.', {timeout: 6000});
    } catch (e) {
      setBusy(false);
      oops(e);
    }
  };
  return (
    <section className="fu-foundhead" aria-label="What Fusion looks for">
      <p>Models on this computer look at new files and guess. The most common guess comes first, and one answer settles the same guess in every file.</p>
      <div>
        <Btn disabled={busy} onPress={older}>Look at older files</Btn>
        {on && <Switch isSelected={on.gender} onChange={gender => set({gender})}>Guess men’s and women’s faces and voices</Switch>}
        {on && <Switch isSelected={on.feelings} onChange={feelings => set({feelings})}>Guess feelings</Switch>}
      </div>
    </section>
  );
}

export default function ReviewPage() {
  let {params} = useLocation();
  let part = (PARTS.find(([p]) => p === params.get('part'))?.[0] || null) as Part | null;
  let {data, reload, left, count, answers, dialogs, easy, takeAll} = useAnswers();
  let [q, setQ] = useState('');
  let shown = left.filter(i => (!part || i.part === part) && (!q.trim() || `${i.question} ${i.detail}`.toLowerCase().includes(q.trim().toLowerCase())));
  let total = PARTS.reduce((a, [p]) => a + count(p), 0);
  let papers = left.flatMap(i => (i.ask.do === 'paper' ? [i.ask.paper] : []));
  let link = (p: Part | null, label: string, n: number) => {
    let href = p ? `/review?part=${p}` : '/review';
    return <a key={href} className="fu-seclink" href={href} aria-current={part === p ? 'page' : undefined} onClick={e => go(e, href)}><span>{label}</span>{data && <span className="fu-count">{n.toLocaleString()}</span>}</a>;
  };
  let listed = left.filter(i => !part || i.part === part).length;
  let more = (part ? count(part) : total) - listed;

  return (
    <div className="fu-review">
      <div className="fu-reviewhead">
        <h1>To review</h1>
        <SearchField aria-label="Find something waiting" placeholder="Find something waiting" value={q} onChange={setQ} styles={style({width: 'full'})} />
        {part === 'papers' && papers.length > 1 && <Btn primary onPress={() => void fileAll(papers).then(reload, oops)}>{`File all ${papers.length}`}</Btn>}
        {part !== 'papers' && easy.homes + easy.kinds > 0 && <Btn onPress={takeAll}>Take every guess</Btn>}
      </div>
      <nav className="fu-reviewparts" aria-label="What is waiting">
        {link(null, 'Everything', total)}
        {/* (what's found keeps its place with nothing waiting: looking at older files starts there) */}
        {PARTS.filter(([p]) => count(p) > 0 || p === part || p === 'found').map(([p, label]) => link(p, label, count(p)))}
      </nav>
      {part === 'found' && <FoundHead />}
      <section aria-label={part ? PARTS.find(([p]) => p === part)![1] : 'Everything waiting'} className="fu-asks">
        {!data && <Loading />}
        {data && !!data.missing.length && <p className="fu-findnote">{`Couldn't read ${data.missing.join(', ')}, so what waits there isn't here.`}</p>}
        {data && !shown.length && (
          <div className="fu-findnone">
            <p><b>{q.trim() ? `Nothing waiting has “${q.trim()}” in it.` : 'Nothing is waiting for you.'}</b></p>
            {!q.trim() && <p>Names, homes, email, approvals and what Fusion found in your files show up here when Fusion needs your answer.</p>}
          </div>
        )}
        <ul>
          {shown.map(item => (
            <Ask key={item.key} item={item}>{answers(item)}</Ask>
          ))}
        </ul>
        {data && !q.trim() && more > 0 && <p className="fu-findnote">{`${plural(more, 'more thing')} after these. They come up as you answer.`} <button type="button" className="fu-link" onClick={reload}>Show the next ones</button></p>}
      </section>
      {dialogs}
    </div>
  );
}
