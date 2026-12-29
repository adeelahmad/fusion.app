// Links to a file or a folder (ADR-194): anyone who has one can open that one thing, until its day or until it's
// stopped. The dialog that makes one, and the list of them all.
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {del, post, qs, useApi} from '../api';
import {copy} from '../components/CopyLine';
import {ErrorNote, Loading} from '../components/Page';
import {date, plural} from '../format';
import {Act} from '../place/parts';
import {navigate} from '../router';
import {folderHref, Item} from './model';

interface Shared {
  id: string; ref: string; name: string; path: string | null; folder: boolean; there: boolean;
  at: number; until: number | null; password: boolean; opened: number; last: number | null; address: string | null;
}
interface Links {links: Shared[]; outside: {address: string; lasting: boolean} | null}

const DAYS: [string, string][] = [['1', 'A day'], ['7', 'A week'], ['30', 'A month'], ['0', 'Until I stop it']];

const about = (l: Shared) => [
  l.there ? '' : 'In the trash or gone, so it opens nothing',
  l.until ? `until ${date(l.until)}` : 'until you stop it',
  l.password ? 'with a password' : '',
  l.opened ? `opened ${plural(l.opened, 'time')}` : 'not opened yet'
].filter(Boolean).join(', ');

async function stop(l: Shared) {
  try {
    await del(`/api/files/share/${l.id}`);
    ToastQueue.positive(`The link to ${l.name} is stopped`, {timeout: 5000});
  } catch (e: any) {
    ToastQueue.negative(e.message, {timeout: 8000});
  }
}

/** Why a link can't be opened by anyone else yet, and the one press that changes it. */
function WayIn({outside, reload}: {outside: Links['outside']; reload: () => void}) {
  let [opening, setOpening] = useState(false);
  let [error, setError] = useState('');
  let waiting = opening && !outside;
  useEffect(() => {
    if (waiting) {
      let t = setInterval(reload, 2000);
      return () => clearInterval(t);
    }
  }, [waiting]);
  if (outside) {
    return outside.lasting ? null : <p className="fu-filenote">This address lasts until Fusion closes. To keep one, connect your own in <a href="/settings/account">Sign-in and remote access</a>.</p>;
  }
  return (
    <div className="fu-linkway">
      <p>{opening && !error ? 'Opening a way in. This takes a few seconds.' : 'Your files are on this computer, so nobody can reach a link yet. Open a way in, and only what you share by a link can be opened through it.'}</p>
      <ErrorNote error={error} />
      <Act main onPress={async () => {
        setOpening(true);
        setError('');
        try {
          await post('/api/mcp/links', {});
          reload();
        } catch (e: any) {
          setError(e.message);
          setOpening(false);
        }
      }}>{opening ? 'Opening…' : 'Open a way in'}</Act>
      <p className="fu-filenote">It goes through Cloudflare's free tunnel. It closes when Fusion does.</p>
    </div>
  );
}

function LinkRow({l, changed, open}: {l: Shared; changed: () => void; open?: boolean}) {
  return (
    <li>
      <span>
        {open ? <a href={l.folder && l.path ? folderHref(l.path) : `/files${qs({show: l.ref})}`} onClick={e => {
          e.preventDefault();
          navigate(l.folder && l.path ? folderHref(l.path) : `/files${qs({show: l.ref})}`);
        }}>{l.name}</a> : <b>{l.address || 'Waiting for a way in'}</b>}
        <i>{about(l)}</i>
      </span>
      {l.address && <Act icon="clipboard" label={`Copy the link to ${l.name}`} onPress={() => void copy(l.address!)}>Copy</Act>}
      <Act label={`Stop the link to ${l.name}`} onPress={() => void stop(l).then(changed)}>Stop</Act>
    </li>
  );
}

export function LinkDialog({i}: {i: Pick<Item, 'path' | 'ref' | 'name' | 'folder'>}) {
  let which = i.ref ? {ref: i.ref} : {path: i.path};
  let res = useApi<Links>(`/api/files/shared${qs(which)}`);
  let [days, setDays] = useState('7');
  let [password, setPassword] = useState('');
  let [busy, setBusy] = useState(false);
  let [error, setError] = useState('');
  let l = res.data;
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">{`Share ${i.name}`}</Heading>
          <Content>
            <p className="fu-filenote">{`Anyone who has the link can open ${i.folder ? 'this folder and what\'s in it' : 'this file'}, and nothing else. It goes as it is: a photo can say where it was taken.`}</p>
            <ErrorNote error={res.error || error} />
            {!l && res.loading && <Loading label="Looking for links" />}
            {!!l?.links.length && <ul className="fu-links" aria-label="Links to it">{l.links.map(x => <LinkRow key={x.id} l={x} changed={res.reload} />)}</ul>}
            {l && (!!l.links.length || !l.outside) && <WayIn outside={l.outside} reload={res.reload} />}
            <form className="fu-linknew" onSubmit={async e => {
              e.preventDefault();
              if (busy) {
                return;
              }
              setBusy(true);
              setError('');
              try {
                let v = await post<Links & {made: Shared}>('/api/files/share', {...which, days: Number(days), password});
                setPassword('');
                res.reload();
                if (v.made.address) {
                  await copy(v.made.address);
                }
              } catch (x: any) {
                setError(x.message);
              }
              setBusy(false);
            }}>
              <Picker label="It works for" selectedKey={days} onSelectionChange={k => setDays(String(k))}>
                {DAYS.map(([k, t]) => <PickerItem key={k} id={k}>{t}</PickerItem>)}
              </Picker>
              <TextField label="Password, if you want one" type="password" autoComplete="new-password" value={password} onChange={setPassword} />
              <Button type="submit" variant="accent" isPending={busy}>{l?.links.length ? 'Make another link' : 'Make a link'}</Button>
            </form>
          </Content>
          <ButtonGroup><Button variant="secondary" onPress={close}>Close</Button></ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

/** Everything shared by a link, on the Files page. */
export function SharedLinks({on}: {on: number}) {
  let res = useApi<Links>(`/api/files/shared?v=${on}`);
  let l = res.data;
  return (
    <>
      <ErrorNote error={res.error} onRetry={res.reload} />
      {!l && res.loading && <Loading label="Looking for links" />}
      {l && !l.links.length && <div className="fu-placeempty"><p>Nothing is shared. Choose Share with a link beside a file or folder, and you can stop it here at any time.</p></div>}
      {!!l?.links.length && (
        <>
          <WayIn outside={l.outside} reload={res.reload} />
          <ul className="fu-links" aria-label="Shared by a link">{l.links.map(x => <LinkRow key={x.id} l={x} changed={res.reload} open />)}</ul>
        </>
      )}
      {!!l?.links.length && <p className="fu-filenote">A link opens while Fusion runs on this computer.</p>}
    </>
  );
}
