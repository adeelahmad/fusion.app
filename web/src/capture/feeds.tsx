// Websites, blogs and podcasts followed: each new entry comes in as a page, each episode as a recording.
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
import {Act, CardHead, Facts} from '../place/parts';

export interface Followed {
  id: string; url: string; title: string; site?: string | null; on: boolean; episodes: boolean; every: number;
  added: number; checked?: number | null; taken: number; last?: number | null; error?: string | null;
}

const EVERY: [number, string][] = [[1, 'Every hour'], [6, 'Every 6 hours'], [24, 'Every day'], [168, 'Every week']];
const FIRST: [number, string][] = [[0, 'Only what comes from now on'], [5, 'The last 5'], [20, 'The last 20'], [100, 'The last 100']];
const oops = (e: any) => {
  ToastQueue.negative(e?.message || String(e));
};

export function FeedCard({f, reload}: {f: Followed; reload: () => void}) {
  let [busy, setBusy] = useState(false);
  let set = (v: Partial<Followed>) => patch(`/api/feeds/${f.id}`, v).then(reload, oops);
  let look = () => {
    setBusy(true);
    post<{taken: number}>('/api/feeds/check', {id: f.id}).then(r => {
      ToastQueue.positive(r.taken ? `${plural(r.taken, 'new item')} taken in` : 'Nothing new', {timeout: 4000});
      reload();
    }, oops).finally(() => setBusy(false));
  };
  return (
    <>
      <CardHead type="Website or podcast you follow" title={f.title} meta={f.site || f.url}>
        {f.on ? <Act main icon="add" onPress={look}>{busy ? 'Looking' : 'Look now'}</Act> : <Act main icon="play" onPress={() => set({on: true})}>Turn on</Act>}
        {f.on && <Act icon="pause" onPress={() => set({on: false})}>Turn off</Act>}
        <Act icon="close" onPress={() => del(`/api/feeds/${f.id}`).then(() => {
          ToastQueue.positive('Not followed any more. What it brought stays.', {timeout: 4000});
          reload();
        }, oops)}>Stop following</Act>
      </CardHead>
      {f.error && <p className="fu-capnote" data-bad>{f.error}</p>}
      <Facts rows={[['Taken in', f.taken ? plural(f.taken, 'item') : 'Nothing yet'], ['Last new item', f.last ? ago(f.last) : ''], ['Last checked', f.checked ? ago(f.checked) : 'Not yet'], ['Feed', <span className="fu-cappath">{f.url}</span>]]} />
      <div className="fu-feedset">
        <Picker label="Look" selectedKey={String(EVERY.find(([h]) => h >= f.every)?.[0] ?? 168)} onSelectionChange={k => set({every: Number(k)})}>
          {EVERY.map(([h, t]) => <PickerItem key={h} id={String(h)}>{t}</PickerItem>)}
        </Picker>
        <Switch isSelected={f.episodes} onChange={v => set({episodes: v})}>Take episodes in and write down what is said</Switch>
      </div>
    </>
  );
}

export function FollowDialog({onDone}: {onDone: () => void}) {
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
        let send = () => run(async () => `You follow ${(await post<{feed: Followed}>('/api/feeds', {url: url.trim(), first: Number(first)})).feed.title} now`);
        let list = () => {
          let pick = document.createElement('input');
          pick.type = 'file';
          pick.accept = '.opml,.xml';
          pick.onchange = () => {
            let file = pick.files?.[0];
            if (file) {
              void run(async () => {
                let r = await post<{added: number; already: number}>('/api/feeds/import', {opml: await file.text(), first: Number(first)});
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
                <TextField label="Website, feed or podcast" value={url} onChange={setUrl} autoFocus inputMode="url" placeholder="https://" description="New pages and episodes come in by themselves. The site must have a feed (RSS); most blogs, news sites and podcasts do." />
                <Picker label="Start with" selectedKey={first} onSelectionChange={k => setFirst(String(k))}>
                  {FIRST.map(([n, t]) => <PickerItem key={n} id={String(n)}>{t}</PickerItem>)}
                </Picker>
              </form>
              <p><button type="button" className="fu-link" disabled={busy} onClick={list}>Bring your list from another app (OPML)</button></p>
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
