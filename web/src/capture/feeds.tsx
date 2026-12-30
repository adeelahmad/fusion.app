// Websites, blogs and podcasts followed: each new entry comes in as a page, and each episode as a recording if asked for.
// What they wrote is read at /feeds (web/src/feeds).
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content, Dialog, Heading} from '@react-spectrum/s2/Dialog';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {del, patch, post} from '../api';
import {ErrorNote} from '../components/Page';
import {ago, plural} from '../format';
import {type Followed, oops} from '../feeds/model';
import {Act, CardHead, Facts} from '../place/parts';

export type {Followed};


const EVERY: [number, string][] = [[1, 'Every hour'], [6, 'Every 6 hours'], [24, 'Every day'], [168, 'Every week']];
const FIRST: [number, string][] = [[0, 'Only what comes from now on'], [5, 'The last 5'], [20, 'The last 20'], [100, 'The last 100']];

/** Stops following, and says what stays. */
const stop = (f: Followed) => del(`/api/feeds/${f.id}`).then(() => ToastQueue.positive(`You don’t follow ${f.title} any more. What’s in your library stays.`, {timeout: 5000}));

/** What's done with new posts: kept in the library or only listed, and whether their episodes are downloaded. */
interface How {leave: boolean; episodes: boolean; group: string}
function HowFields({how, set, groups}: {how: How; set: (h: How) => void; groups: string[]}) {
  return (
    <>
      <TextField label="Group" value={how.group} onChange={group => set({...how, group})} description={groups.length ? `Yours: ${groups.join(', ')}` : 'Like News or Cooking. Leave it empty for none.'} />
      <Switch isSelected={!how.leave} onChange={v => set({...how, leave: !v})}>Keep every post in your library, to search and link</Switch>
      <Switch isSelected={how.episodes} onChange={episodes => set({...how, episodes})}>Download episodes and write down what is said</Switch>
    </>
  );
}

function Every({f, set}: {f: number; set: (n: number) => void}) {
  return (
    <Picker label="Look for new posts" selectedKey={String(EVERY.find(([h]) => h >= f)?.[0] ?? 168)} onSelectionChange={k => set(Number(k))}>
      {EVERY.map(([h, t]) => <PickerItem key={h} id={String(h)}>{t}</PickerItem>)}
    </Picker>
  );
}

export function FeedCard({f, reload}: {f: Followed; reload: () => void}) {
  let [busy, setBusy] = useState(false);
  let set = (v: Partial<Followed>) => patch(`/api/feeds/${f.id}`, v).then(reload, oops);
  let look = () => {
    setBusy(true);
    post<{taken: number}>('/api/feeds/check', {id: f.id}).then(r => {
      ToastQueue.positive(r.taken ? plural(r.taken, 'new post') : 'Nothing new', {timeout: 4000});
      reload();
    }, oops).finally(() => setBusy(false));
  };
  return (
    <>
      <CardHead type="Website or podcast you follow" title={f.title} meta={f.site || f.url}>
        <Act main icon="feed" href={`/feeds?feed=${f.id}`}>Read</Act>
        {f.on ? <Act icon="refresh" onPress={look}>{busy ? 'Looking' : 'Look now'}</Act> : <Act icon="play" onPress={() => set({on: true})}>Turn on</Act>}
        {f.on && <Act icon="pause" onPress={() => set({on: false})}>Turn off</Act>}
        <Act icon="close" onPress={() => stop(f).then(reload, oops)}>Stop following</Act>
      </CardHead>
      {f.error && <p className="fu-capnote" data-bad>{f.error}</p>}
      <Facts rows={[['Not read yet', f.unread ? plural(f.unread, 'post') : 'None'], ['Taken in', f.taken ? plural(f.taken, 'item') : 'Nothing yet'], ['Last new item', f.last ? ago(f.last) : ''], ['Last checked', f.checked ? ago(f.checked) : 'Not yet'], ['Feed', <span className="fu-cappath">{f.url}</span>]]} />
      <div className="fu-feedset">
        <Every f={f.every} set={every => set({every})} />
        <Switch isSelected={!f.leave} onChange={v => set({leave: !v})}>Keep every post in your library, to search and link</Switch>
        <Switch isSelected={f.episodes} onChange={v => set({episodes: v})}>Download episodes and write down what is said</Switch>
      </div>
    </>
  );
}

/** What a site is called, its group, how often it's looked at, and what's kept. `onDone(true)`: it isn't followed any more. */
export function ChangeDialog({f, groups, onDone}: {f: Followed; groups: string[]; onDone: (gone?: boolean) => void}) {
  let [title, setTitle] = useState(f.title);
  let [every, setEvery] = useState(f.every);
  let [on, setOn] = useState(f.on);
  let [how, setHow] = useState<How>({leave: f.leave, episodes: f.episodes, group: f.group || ''});
  let [busy, setBusy] = useState(false);
  let [error, setError] = useState('');
  return (
    <Dialog size="S">
      {({close}) => {
        let run = async (go: () => Promise<unknown>, gone: boolean) => {
          setBusy(true);
          setError('');
          try {
            await go();
            onDone(gone);
            close();
          } catch (e: any) {
            setError(e.message);
          } finally {
            setBusy(false);
          }
        };
        let save = () => run(() => patch(`/api/feeds/${f.id}`, {title, every, on, ...how}), false);
        return (
          <>
            <Heading slot="title">{f.title}</Heading>
            <Content>
              <form className="fu-feedset" onSubmit={e => {
                e.preventDefault();
                void save();
              }}>
                <TextField label="Name" value={title} onChange={setTitle} description={f.url} />
                <HowFields how={how} set={setHow} groups={groups} />
                <Every f={every} set={setEvery} />
                <Switch isSelected={on} onChange={setOn}>On</Switch>
              </form>
              <p><button type="button" className="fu-link" disabled={busy} onClick={() => run(() => stop(f), true)}>Stop following</button></p>
              <ErrorNote error={error} />
            </Content>
            <ButtonGroup>
              <Button variant="secondary" onPress={close}>Cancel</Button>
              <Button variant="accent" isPending={busy} isDisabled={!title.trim()} onPress={save}>Save</Button>
            </ButtonGroup>
          </>
        );
      }}
    </Dialog>
  );
}

export function FollowDialog({onDone, groups = []}: {onDone: () => void; groups?: string[]}) {
  let [how, setHow] = useState<How>({leave: false, episodes: false, group: ''});
  let [url, setUrl] = useState('');
  let [first, setFirst] = useState('5');
  let [busy, setBusy] = useState(false);
  let [error, setError] = useState('');
  return (
    <Dialog size="S">
      {({close}) => {
        let run = async (go: () => Promise<string>) => {
          setBusy(true);
          setError('');
          try {
            ToastQueue.positive(await go(), {timeout: 5000});
            onDone();
            close();
          } catch (e: any) {
            setError(e.message);
          } finally {
            setBusy(false);
          }
        };
        let send = () => run(async () => `You follow ${(await post<{feed: Followed}>('/api/feeds', {url: url.trim(), first: Number(first), ...how})).feed.title} now`);
        let list = () => {
          let pick = document.createElement('input');
          pick.type = 'file';
          pick.accept = '.opml,.xml';
          pick.onchange = () => {
            let file = pick.files?.[0];
            if (file) {
              void run(async () => {
                let r = await post<{added: number; already: number}>('/api/feeds/import', {opml: await file.text(), first: Number(first), leave: how.leave, episodes: how.episodes});
                return `${plural(r.added, 'feed')} added${r.already ? `, ${r.already} followed already` : ''}`;
              });
            }
          };
          pick.click();
        };
        return (
          <>
            <Heading slot="title">Follow a website or podcast</Heading>
            <Content>
              <form className="fu-feedset" onSubmit={e => {
                e.preventDefault();
                void send();
              }}>
                <TextField label="Website, feed or podcast" value={url} onChange={setUrl} autoFocus inputMode="url" placeholder="example.com" description="A blog, a news site, a podcast, a YouTube channel. Its address is enough; most have a feed (RSS), and Fusion finds it." />
                <Picker label="Start with" selectedKey={first} onSelectionChange={k => setFirst(String(k))}>
                  {FIRST.map(([n, t]) => <PickerItem key={n} id={String(n)}>{t}</PickerItem>)}
                </Picker>
                <HowFields how={how} set={setHow} groups={groups} />
              </form>
              <p><button type="button" className="fu-link" disabled={busy} onClick={list}>Bring your list from another reader (OPML)</button></p>
              <ErrorNote error={error} />
            </Content>
            <ButtonGroup>
              <Button variant="secondary" onPress={close}>Cancel</Button>
              <Button variant="accent" isPending={busy} isDisabled={!url.trim()} onPress={send}>Follow</Button>
            </ButtonGroup>
          </>
        );
      }}
    </Dialog>
  );
}
