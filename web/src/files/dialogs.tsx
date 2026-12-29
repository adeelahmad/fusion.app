// The Files page's dialogs: a name (a new folder, another name), where to move things, and two files with one name.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Form} from '@react-spectrum/s2/Form';
import {Heading} from '@react-spectrum/s2/Heading';
import {TextField} from '@react-spectrum/s2/TextField';
import {post, qs, useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {Line} from '../shell/icons';
import {Crumb, Folder, Item, keyOf, named, Place} from './model';

export function NameDialog({title, label, was = '', does, save}: {title: string; label: string; was?: string; does: string; save: (name: string) => Promise<unknown>}) {
  let [name, setName] = useState(was);
  let [error, setError] = useState('');
  let [busy, setBusy] = useState(false);
  return (
    <Dialog size="S">
      {({close}) => {
        let go = async () => {
          if (!name.trim() || busy) {
            return;
          }
          setBusy(true);
          setError('');
          try {
            await save(name.trim());
            close();
          } catch (e: any) {
            setError(e.message);
          }
          setBusy(false);
        };
        return (
          <>
            <Heading slot="title">{title}</Heading>
            <Content>
              <Form onSubmit={e => {
                e.preventDefault();
                void go();
              }}><TextField label={label} value={name} onChange={setName} autoFocus /></Form>
              <ErrorNote error={error} />
            </Content>
            <ButtonGroup>
              <Button variant="secondary" onPress={close}>Cancel</Button>
              <Button variant="accent" isPending={busy} isDisabled={!name.trim() || name.trim() === was} onPress={() => void go()}>{does}</Button>
            </ButtonGroup>
          </>
        );
      }}
    </Dialog>
  );
}

/** The folders, one inside another, to pick the one things go to. */
export function MoveDialog({items, from, places, move}: {items: Item[]; from: string | null; places: Place[]; move: (to: Crumb) => Promise<unknown>}) {
  let [at, setAt] = useState<string | null>(from ?? places[0]?.path ?? null);
  let res = useApi<Folder>(at ? `/api/files/in${qs({path: at})}` : null);
  let [busy, setBusy] = useState(false);
  let [making, setMaking] = useState('');
  let [error, setError] = useState('');
  let moving = new Set(items.map(keyOf));
  let d = res.data?.path === at ? res.data : null;
  let folders = d?.items.filter(i => i.folder && !moving.has(keyOf(i))) || [];
  let step = (path: string | null) => {
    setError('');
    setAt(path);
  };
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">{`Move ${named(items)}`}</Heading>
          <Content>
            <nav className="fu-crumbs" aria-label="Where it goes">
              <ol>
                <li><button type="button" onClick={() => step(null)}>All folders</button></li>
                {(d?.trail || []).map(c => <li key={c.path}><button type="button" aria-current={c.path === at || undefined} onClick={() => step(c.path)}>{c.name}</button></li>)}
              </ol>
            </nav>
            <ErrorNote error={res.error || error} />
            {!d && at && res.loading && <Loading label="Opening the folder" />}
            <ul className="fu-filepick">
              {at ? folders.map(f => <li key={f.path}><button type="button" onClick={() => step(f.path)}><Line name="folder" size={20} />{f.name}</button></li>)
                : places.filter(p => p.here).map(p => <li key={p.path}><button type="button" onClick={() => step(p.path)}><Line name="folder" size={20} />{p.name}</button></li>)}
              {d && !folders.length && <li className="fu-filenone">No folders in here.</li>}
            </ul>
            {d && (
              <Form onSubmit={e => {
                e.preventDefault();
                if (making.trim()) {
                  post('/api/files/folder', {in: at, name: making.trim()}).then(r => {
                    setMaking('');
                    step(r.path);
                  }).catch(x => setError(x.message));
                }
              }}><TextField label="New folder here" value={making} onChange={setMaking} description="Press Enter to make it." /></Form>
            )}
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isPending={busy} isDisabled={!d || at === from} onPress={async () => {
              setBusy(true);
              await move({name: d!.name, path: d!.path});
              close();
            }}>{d ? `Move to ${d.name}` : 'Move'}</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

/** Files being added have the name of some that are there already. */
export function SameNameDialog({names, folder, choose}: {names: string[]; folder: string; choose: (same?: 'replace') => void}) {
  let one = names.length === 1;
  return (
    <Dialog size="S">
      {({close}) => (
        <>
          <Heading slot="title">{one ? `${names[0]} is in ${folder} already` : `${names.length} of these are in ${folder} already`}</Heading>
          <Content>{`Replace ${one ? 'it' : 'them'}, and what's there now is kept as an earlier version you can go back to. Or keep both.`}</Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={() => {
              close();
              choose();
            }}>Keep both</Button>
            <Button variant="accent" onPress={() => {
              close();
              choose('replace');
            }}>Replace</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
