// Down the side of the calendar: a small month to go to a day with, and every calendar, shown or hidden with its box.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content, Dialog, DialogContainer, Heading} from '@react-spectrum/s2/Dialog';
import {del, patch, post} from '../api';
import {Connect, disconnect} from '../dav/Connect';
import {ago, plural} from '../format';
import {Choice, Menu} from '../mail/bits';
import {oops, told} from '../people/paperwork';
import {Line} from '../shell/icons';
import {Account, Calendar, CalendarView, Colour, COLOURS, monthName, step} from './model';
import {Mini} from './Month';

const HOW: [string, string[]][] = [
  ['Outlook.com and Microsoft 365', ['On the web, open Settings, Calendar, Shared calendars.', 'Under “Publish a calendar”, choose the calendar, let it show all details, and press Publish.', 'Copy the ICS link.']],
  ['A calendar someone publishes', ['Look for “iCal”, “ICS” or “Subscribe” on its page: a school, a club, public holidays.', 'Copy that address.']],
  ['Google, only to read it', ['On a computer, open calendar.google.com, then Settings.', 'Under “Settings for my calendars”, choose your calendar.', 'Under “Integrate calendar”, copy “Secret address in iCal format”.']]
];

/** Another calendar: an account's, one at an address, a file's events, or a new one. */
export function AddCalendar({calendars, first, close, onDone}: {calendars: Calendar[]; first: string; close: () => void; onDone: () => void}) {
  let [way, setWay] = useState<'account' | 'address' | 'file' | 'new'>('account');
  let [url, setUrl] = useState('');
  let [file, setFile] = useState<File | null>(null);
  let [into, setInto] = useState(first);
  let [name, setName] = useState('');
  let [busy, setBusy] = useState(false);
  let ready = way === 'address' ? !!url.trim() : way === 'file' ? !!file : !!name.trim();
  let save = async () => {
    if (!ready || busy || way === 'account') {
      return;
    }
    setBusy(true);
    try {
      let body = way === 'address' ? {url, name} : way === 'file' ? {ics: await file!.text(), into: into || undefined, name: name || file!.name.replace(/\.ics$/i, '')} : {name};
      let r = await post<{calendar?: Calendar; events: number}>('/api/calendar/calendars', body);
      told(r.calendar ? `${r.calendar.name} is in Fusion.` : `${plural(r.events, 'event')} added to ${calendars.find(c => c.id === into)?.name}.`);
      onDone();
      close();
    } catch (e) {
      oops(e);
      setBusy(false);
    }
  };
  let ways: [typeof way, string][] = [['account', 'Sign in'], ['address', 'An address'], ['file', 'A file'], ['new', 'New calendar']];
  return (
    <Dialog size="M">{() => <>
      <Heading slot="title">Add a calendar</Heading>
      <Content>
        <div className="fu-calways" role="group" aria-label="How">{ways.map(([w, l]) => <button key={w} type="button" aria-pressed={way === w} onClick={() => setWay(w)}>{l}</button>)}</div>
        {way === 'account' ? <Connect service="calendars" back="/calendar" onDone={a => {
          told(`Your ${a.name} calendars are in Fusion. Their events come in now.`);
          onDone();
          close();
        }} /> : (
          <form className="fu-paperform fu-calform" onSubmit={e => {
            e.preventDefault();
            void save();
          }}>
            {way === 'address' && <>
              <label>The calendar’s address<input value={url} autoFocus inputMode="url" autoComplete="off" spellCheck={false} placeholder="https://…/basic.ics or webcal://…" onChange={e => setUrl(e.target.value)} /></label>
              <div><p>Where to find it:</p>{HOW.map(([app, steps]) => <details key={app}><summary>{app}</summary><ol className="fu-calsteps">{steps.map(s => <li key={s}>{s}</li>)}</ol></details>)}</div>
            </>}
            {way === 'file' && <>
              <label>An .ics file<input type="file" accept=".ics,text/calendar" onChange={e => setFile(e.target.files?.[0] || null)} /></label>
              <label>Put its events in<select value={into} onChange={e => setInto(e.target.value)}>{calendars.filter(c => c.writes).map(c => <option key={c.id} value={c.id}>{c.name}</option>)}<option value="">A calendar of its own, only to read</option></select></label>
            </>}
            {(way !== 'file' || !into) && <label>{way === 'new' ? 'Its name' : 'Its name here, if you want another'}<input value={name} autoFocus={way === 'new'} maxLength={80} autoComplete="off" onChange={e => setName(e.target.value)} /></label>}
            <p className="fu-muted">{way === 'address' ? 'Fusion looks at it every hour and never changes it. The address stays on this computer.' : way === 'file' ? 'The file is read once.' : 'It’s kept on this computer. For one that’s on your phone too, sign in to its account.'}</p>
            <button type="submit" hidden />
          </form>
        )}
      </Content>
      <ButtonGroup>
        <Button variant="secondary" onPress={close}>Cancel</Button>
        {way !== 'account' && <Button variant="accent" isPending={busy} isDisabled={!ready} onPress={() => void save()}>{way === 'new' ? 'Create' : 'Add'}</Button>}
      </ButtonGroup>
    </>}</Dialog>
  );
}

function ChangeCalendar({c, close, onDone}: {c: Calendar; close: () => void; onDone: () => void}) {
  let [name, setName] = useState(c.name);
  let [colour, setColour] = useState<Colour>(c.colour);
  let [every, setEvery] = useState(c.every);
  let [remind, setRemind] = useState(c.remind);
  let save = () => patch(`/api/calendar/calendars/${c.id}`, {name, colour, every: every || 1, remind}).then(() => {
    onDone();
    close();
  }, oops);
  let lengths = [1, 3, 6, 12, 24];
  return (
    <Dialog size="S">{() => <>
      <Heading slot="title">{`Change ${c.name}`}</Heading>
      <Content>
        <form className="fu-paperform fu-calform" onSubmit={e => {
          e.preventDefault();
          void save();
        }}>
          <label>Name<input value={name} autoFocus maxLength={80} onChange={e => setName(e.target.value)} /></label>
          <fieldset className="fu-calcolours"><legend>Colour</legend>{COLOURS.map(k => <label key={k} data-colour={k} title={k}><input type="radio" name="colour" checked={colour === k} onChange={() => setColour(k)} aria-label={k} /><i aria-hidden /></label>)}</fieldset>
          {c.kind === 'address' && <label>Look for changes<select value={every} onChange={e => setEvery(Number(e.target.value))}>{[...new Set([...lengths, every])].sort((a, b) => a - b).map(n => <option key={n} value={n}>{n === 1 ? 'Every hour' : `Every ${n} hours`}</option>)}</select></label>}
          {!['birthdays', 'todos'].includes(c.kind) && <label className="fu-calcheck"><input type="checkbox" checked={remind} onChange={e => setRemind(e.target.checked)} />Remind me of its events</label>}
          <button type="submit" hidden />
        </form>
      </Content>
      <ButtonGroup>
        <Button variant="secondary" onPress={close}>Cancel</Button>
        <Button variant="accent" isDisabled={!name.trim()} onPress={() => void save()}>Save</Button>
      </ButtonGroup>
    </>}</Dialog>
  );
}

/** Whether something that can't be put back should go. */
function Sure({title, text, yes, onYes, onClose}: {title: string; text: string; yes: string; onYes: () => void; onClose: () => void}) {
  return (
    <Dialog size="S">{() => <>
      <Heading slot="title">{title}</Heading>
      <Content>{text}</Content>
      <ButtonGroup><Button variant="secondary" onPress={onClose}>Cancel</Button><Button variant="negative" onPress={onYes}>{yes}</Button></ButtonGroup>
    </>}</Dialog>
  );
}

const ABOUT: Partial<Record<Calendar['kind'], (c: Calendar) => string>> = {
  address: c => `${c.host}${c.checked ? `, read ${ago(c.checked)}` : ''}`,
  file: () => 'From a file', email: () => 'Invitations from people you know, and ones you say yes to'
};

export function Side({view, day, onDay, onAdd, reload}: {view: CalendarView; day: string; onDay: (d: string) => void; onAdd: () => void; reload: () => void}) {
  let [month, setMonth] = useState(day);
  let [from, setFrom] = useState(day);
  if (from !== day) {
    setFrom(day);
    setMonth(day);
  }
  let [asks, setAsks] = useState<{change: Calendar} | {remove: Calendar} | {account: Account} | null>(null);
  let [opened, setOpened] = useState(0);
  let [looking, setLooking] = useState(false);
  let ask = (a: typeof asks) => {
    setOpened(n => n + 1);
    setAsks(a);
  };
  let set = (c: Calendar, v: object) => patch(`/api/calendar/calendars/${c.id}`, v).then(reload, oops);
  let only = async (c: Calendar) => {
    let alone = view.calendars.every(x => x.on === (x.id === c.id));
    await Promise.all(view.calendars.filter(x => x.on !== (alone || x.id === c.id)).map(x => patch(`/api/calendar/calendars/${x.id}`, {on: alone || x.id === c.id}))).catch(oops);
    reload();
  };
  let drop = (c: Calendar) => del(`/api/calendar/calendars/${c.id}`).then(() => {
    told(c.kind === 'local' ? `${c.name} is deleted.` : `${c.name} is removed from Fusion. The calendar itself is as it was.`);
    reload();
  }, oops);
  let choices = (c: Calendar): Choice[] => [
    {id: 'change', label: 'Name, colour and reminders', icon: 'tune', onPick: () => ask({change: c})},
    {id: 'only', label: view.calendars.every(x => x.on === (x.id === c.id)) ? 'Show all of them' : 'Show only this one', icon: 'check', onPick: () => void only(c)},
    ...(c.writes && c.id !== view.first ? [{id: 'first', label: 'Put new events here', icon: 'calendar', onPick: () => void set(c, {first: true})} as Choice] : []),
    ...(c.writes ? [{id: 'save', label: 'Save as a file', icon: 'download', onPick: () => { window.location.href = `/api/calendar/events.ics?calendar=${encodeURIComponent(c.id)}`; }} as Choice] : []),
    ...(['address', 'file', 'local'].includes(c.kind) ? [{id: 'remove', label: c.kind === 'local' ? 'Delete' : 'Remove', icon: 'bin', line: true, onPick: () => (c.kind === 'address' ? void drop(c) : ask({remove: c}))} as Choice] : [])
  ];
  let list = (cs: Calendar[]) => (
    <ul>{cs.map(c => (
      <li key={c.id} data-colour={c.colour}>
        <label title={ABOUT[c.kind]?.(c)}><input type="checkbox" checked={c.on} onChange={e => void set(c, {on: e.target.checked})} /><i aria-hidden><Line name="check" size={14} width={3} /></i><span>{c.name}</span></label>
        {c.id === view.first && view.calendars.filter(x => x.writes).length > 1 && <small title="New events go here">New</small>}
        <Menu icon="dots" label={`More for ${c.name}`} choices={choices(c)} />
        {c.error && <p className="fu-calbad">{c.error}</p>}
      </li>
    ))}</ul>
  );
  let mine = view.calendars.filter(c => !c.account && !['address', 'file'].includes(c.kind));
  let read = view.calendars.filter(c => ['address', 'file'].includes(c.kind));
  let look = () => {
    setLooking(true);
    post('/api/calendar/calendars/check').then(reload, oops).finally(() => setLooking(false));
  };
  return (
    <div className="fu-calside">
      <div className="fu-calminihead">
        <b aria-live="polite">{monthName(month)}</b>
        <button type="button" className="fu-iconbtn" aria-label="The month before" onClick={() => setMonth(m => step('month', m, -1, false))}><Line name="prev" size={20} /></button>
        <button type="button" className="fu-iconbtn" aria-label="The month after" onClick={() => setMonth(m => step('month', m, 1, false))}><Line name="next" size={20} /></button>
      </div>
      <Mini month={month} day={day} today={view.today} onDay={onDay} />
      <section aria-label="On this computer"><h2>In Fusion</h2>{list(mine)}</section>
      {view.accounts.map(a => (
        <section key={a.id} aria-label={`${a.name}, ${a.user}`}>
          <h2><span title={a.user}>{`${a.name} · ${a.user}`}</span><Menu icon="dots" label={`More for ${a.name}, ${a.user}`} choices={[{id: 'drop', label: 'Stop using this account', icon: 'close', onPick: () => ask({account: a})}]} /></h2>
          {a.error && <p className="fu-calbad" role="status">{a.error}</p>}
          {list(view.calendars.filter(c => c.account === a.id))}
        </section>
      ))}
      {read.length > 0 && <section aria-label="Only read"><h2>Only read</h2>{list(read)}</section>}
      <div className="fu-calsidefoot">
        <button type="button" className="fu-calplain" onClick={onAdd}><Line name="add" size={18} />Add a calendar</button>
        {(view.accounts.length > 0 || read.some(c => c.kind === 'address')) && <button type="button" className="fu-calplain" disabled={looking} onClick={look}><Line name="refresh" size={18} />{looking || view.busy ? 'Looking for changes' : 'Look for changes now'}</button>}
      </div>
      <DialogContainer onDismiss={() => setAsks(null)}>
        {!asks ? null : 'change' in asks ? <ChangeCalendar key={opened} c={asks.change} close={() => setAsks(null)} onDone={reload} />
          : 'remove' in asks ? <Sure key={opened} title={`${asks.remove.kind === 'local' ? 'Delete' : 'Remove'} ${asks.remove.name}?`} text={asks.remove.kind === 'local' ? 'Its events go with it. This can’t be undone: save it as a file first if you want to keep them.' : 'Its events leave Fusion. You can add the file again.'} yes={asks.remove.kind === 'local' ? 'Delete' : 'Remove'} onClose={() => setAsks(null)} onYes={() => {
            void drop((asks as {remove: Calendar}).remove);
            setAsks(null);
          }} />
            : <Sure key={opened} title={`Stop using ${asks.account.name}?`} text={`The calendars of ${asks.account.user} leave Fusion and stay as they are at ${asks.account.name}. A change that hasn’t been sent yet is lost.`} yes="Stop using it" onClose={() => setAsks(null)} onYes={() => {
              let a = (asks as {account: Account}).account;
              setAsks(null);
              disconnect(a.id, 'calendars').then(() => {
                told(`Fusion doesn’t use ${a.name} for calendars any more.`);
                reload();
              }, oops);
            }} />}
      </DialogContainer>
    </div>
  );
}
