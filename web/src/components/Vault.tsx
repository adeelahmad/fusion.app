// The private vault (ADR-150): moving a file of your own in, where it's locked, and out again. The button is on the
// file's page, the list on System › Backups. The vault can have a passphrase of its own (ADR-226): while it's locked,
// Fusion knows nothing of what's in it.
import {useEffect, useState, type ReactNode} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Lock from '@react-spectrum/s2/icons/Lock';
import LockOpen from '@react-spectrum/s2/icons/LockOpen';
import {post, useApi} from '../api';
import {date, plural, size} from '../format';
import {runInBackground} from '../jobs';
import {navigate} from '../router';
import {ErrorNote, Page, PageHeader, Section} from './Page';

interface Item {id: string; name: string; was: string; size: number | null; at: number; left: boolean; copies: number}
interface OwnLockState {on: boolean; open: boolean; minutes: number}
/** `hidden`: the ids of what's in there while the vault is locked. */
interface Vault {ready: boolean; items: Item[]; hidden: string[]; lock: OwnLockState}

const quiet = style({font: 'body', color: 'neutral-subdued'});
const list = style({listStyleType: 'none', margin: 0, padding: 0, display: 'flex', flexDirection: 'column', gap: 12});
const line = style({display: 'flex', gap: 12, alignItems: 'center', justifyContent: 'space-between'});
const title = style({font: 'body', color: 'neutral'});

const column = style({display: 'flex', flexDirection: 'column', gap: 16});
const buttons = style({display: 'flex', gap: 12, flexWrap: 'wrap'});

/** While something of the vault is on the page, using the page counts as using the vault. */
function useKeptOpen(open: boolean) {
  useEffect(() => {
    if (!open) {
      return;
    }
    let last = 0;
    let used = () => {
      if (Date.now() - last > 30000) {
        last = Date.now();
        post('/api/encryption/vault/used', {}).catch(() => {});
      }
    };
    let kinds = ['pointerdown', 'pointermove', 'keydown', 'wheel', 'touchmove'];
    kinds.forEach(k => window.addEventListener(k, used, {passive: true}));
    return () => kinds.forEach(k => window.removeEventListener(k, used));
  }, [open]);
}

/** A dialog that asks for words nobody should see, and stays until Fusion takes them. */
function Ask({title: heading, children, action, path, fields, body, onDone, done}: {
  title: string; children: ReactNode; action: string; path: string; done?: string; onDone: () => void;
  fields: {name: string; label: string; description?: string; fresh?: boolean}[];
  body?: (v: Record<string, string>) => string | null;
}) {
  let [v, setV] = useState<Record<string, string>>({});
  let [busy, setBusy] = useState(false);
  let [error, setError] = useState<string | null>(null);
  let send = async (close: () => void) => {
    let wrong = body?.(v);
    if (wrong) {
      setError(wrong);
      return;
    }
    setBusy(true);
    setError(null);
    try {
      let {again: _again, ...rest} = v;
      await post(path, rest);
      setV({});
      close();
      if (done) {
        ToastQueue.positive(done, {timeout: 5000});
      }
      onDone();
    } catch (e: any) {
      setError(e.message || 'Try again.');
    } finally {
      setBusy(false);
    }
  };
  let ready = fields.every(f => v[f.name]?.trim());
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">{heading}</Heading>
          <Content>
            <form className={column} onSubmit={e => {
              e.preventDefault();
              if (ready && !busy) {
                void send(close);
              }
            }}>
              <span>{children}</span>
              {fields.map((f, i) => (
                <TextField key={f.name} label={f.label} description={f.description} type="password" autoFocus={i === 0} isRequired
                  autoComplete={f.fresh ? 'new-password' : 'off'} value={v[f.name] ?? ''} onChange={t => setV(o => ({...o, [f.name]: t}))} />
              ))}
              {error && <InlineAlert variant="negative"><Heading>That didn't work</Heading><Content>{error[0].toUpperCase() + error.slice(1)}</Content></InlineAlert>}
              {/* (so Enter sends it) */}
              <button type="submit" hidden />
            </form>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Cancel</Button>
            <Button variant="accent" isDisabled={!ready} isPending={busy} onPress={() => void send(close)}>{action}</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

const SECRET = {name: 'secret', label: "The vault's passphrase", description: 'Your recovery key works too.'};
const FRESH = [
  {name: 'passphrase', label: 'New passphrase', description: '12 characters or more. Four or five unrelated words are good.', fresh: true},
  {name: 'again', label: 'The same again', fresh: true}
];
const twice = (v: Record<string, string>) => v.passphrase === v.again ? null : "The two passphrases aren't the same.";

function OpenVault({onDone}: {onDone: () => void}) {
  return (
    <DialogTrigger>
      <Button variant="accent">Open the vault</Button>
      <Ask title="Open the vault" action="Open" path="/api/encryption/vault/open" fields={[SECRET]} onDone={onDone}>
        It locks itself again when nobody has used it for 10 minutes, when this computer sleeps, and when Fusion closes.
      </Ask>
    </DialogTrigger>
  );
}

/** The vault's own passphrase: set, opened, locked, changed, taken away. */
function OwnLock({v, onChanged}: {v: Vault; onChanged: () => void}) {
  let [busy, setBusy] = useState(false);
  if (!v.lock.on) {
    return v.ready ? (
      <div className={column}>
        <span className={quiet}>The vault can have a passphrase of its own. While it's locked, nobody at this computer sees what's in it, and neither do search and AI.</span>
        <div>
          <DialogTrigger>
            <Button variant="primary">Give it a passphrase</Button>
            <Ask title="A passphrase for the vault" action="Lock the vault" path="/api/encryption/vault/passphrase" body={twice} onDone={onChanged} done="The vault is locked"
              fields={[...FRESH, {name: 'recovery_key', label: 'Your recovery key', description: 'It opens the vault too, if you forget the passphrase.'}]}>
              Fusion can't open the vault without it, and can't tell you what it is. With the passphrase and the recovery key both lost, what's in the vault is gone.
            </Ask>
          </DialogTrigger>
        </div>
      </div>
    ) : null;
  }
  if (!v.lock.open) {
    return (
      <div className={column}>
        <span className={quiet}>{v.hidden.length ? `Locked, with ${plural(v.hidden.length, 'file')} in it.` : 'Locked. Nothing is in it yet.'}</span>
        <div><OpenVault onDone={onChanged} /></div>
      </div>
    );
  }
  return (
    <div className={column}>
      <span className={quiet}>{`Open. It locks itself after ${v.lock.minutes} minutes without use.`}</span>
      <div className={buttons}>
        <Button variant="primary" isPending={busy} onPress={async () => {
          setBusy(true);
          try {
            await post('/api/encryption/vault/close', {});
          } catch (e: any) {
            ToastQueue.negative(e.message);
          } finally {
            setBusy(false);
            onChanged();
          }
        }}>Lock it now</Button>
        <DialogTrigger>
          <Button variant="secondary">Change the passphrase</Button>
          <Ask title="Change the vault's passphrase" action="Change it" path="/api/encryption/vault/change" fields={[{...SECRET, label: 'The passphrase it has now'}, ...FRESH]} body={twice} onDone={onChanged} done="The vault has its new passphrase">
            Your recovery key goes on opening it.
          </Ask>
        </DialogTrigger>
        <DialogTrigger>
          <Button variant="secondary">Remove the passphrase</Button>
          <Ask title="Remove the vault's passphrase?" action="Remove it" path="/api/encryption/vault/plain" fields={[SECRET]} onDone={onChanged} done="The vault opens with Fusion again">
            The files stay in the vault, locked with this computer's key. Anyone who can use Fusion here then sees them.
          </Ask>
        </DialogTrigger>
      </div>
    </div>
  );
}

function takeOut(id: string, name: string, onEnd: () => void) {
  return runInBackground({
    title: `Take ${name} out of the vault`,
    request: () => post('/api/encryption/vault/out', {id}),
    done: j => `${name} is an ordinary file again: ${j.result?.path || ''}`,
    onEnd
  });
}

function TakeOut({id, name, was, small, onEnd}: {id: string; name: string; was: string; small?: boolean; onEnd: () => void}) {
  return (
    <DialogTrigger>
      <ActionButton size={small ? 'S' : 'M'} aria-label={`Take out: ${name}`}><LockOpen /><Text>Take out</Text></ActionButton>
      <AlertDialog variant="confirmation" title="Take it out of the vault?" primaryActionLabel="Take it out" cancelLabel="Cancel" onPrimaryAction={() => void takeOut(id, name, onEnd)}>
        {`It goes back to ${was}, as an ordinary file that any app can open.`}
      </AlertDialog>
    </DialogTrigger>
  );
}

/** Move this file to the vault, or take it out. Nothing until the databases are locked, unless it's in there. */
export function VaultButton({id, name, onChanged}: {id: string; name: string; onChanged: () => void}) {
  let res = useApi<Vault>('/api/encryption/vault');
  let inside = res.data?.items.find(i => i.id === id);
  let ended = () => {
    res.reload();
    onChanged();
  };
  let lock = res.data?.lock;
  useKeptOpen(!!inside && !!lock?.open);
  if (lock?.on && !lock.open) {
    return null;
  }
  if (inside) {
    return <TakeOut id={id} name={name} was={inside.was} onEnd={ended} />;
  }
  if (!res.data?.ready) {
    return null;
  }
  return (
    <DialogTrigger>
      <ActionButton><Lock /><Text>Move to the vault</Text></ActionButton>
      <AlertDialog variant="confirmation" title="Move it to the vault?" primaryActionLabel="Move it" cancelLabel="Cancel" onPrimaryAction={() => void runInBackground({
        title: `Move ${name} to the vault`,
        request: () => post('/api/encryption/vault/in', {id}),
        done: () => `${name} is in the vault`,
        onEnd: ended
      })}>
        Fusion locks the file, checks the locked copy, then deletes the readable one from your folder. It still opens and plays in Fusion, and nowhere else. Copies you have in other places, such as Photos, a cloud drive or Time Machine, stay readable.
      </AlertDialog>
    </DialogTrigger>
  );
}

/** The page of a file, or that it's in the vault while that is locked. */
export function BehindVault({id, children}: {id: string; children: ReactNode}) {
  let res = useApi<Vault>('/api/encryption/vault');
  let v = res.data;
  let {reload} = res;
  let inside = !!v?.items.some(i => i.id === id);
  // (it locks itself, and the page goes with it)
  useEffect(() => {
    if (!inside || !v?.lock.on) {
      return;
    }
    let t = setInterval(reload, 15000);
    return () => clearInterval(t);
  }, [inside, v?.lock.on, reload]);
  if (!v?.hidden.includes(id)) {
    return children;
  }
  return (
    <Page width="reading">
      <PageHeader title="In the vault" />
      <Section title="The vault is locked" description="Fusion knows nothing of what's in it until you open it.">
        <div><OpenVault onDone={reload} /></div>
      </Section>
    </Page>
  );
}

/** What's in the vault. */
export function VaultSection() {
  let res = useApi<Vault>('/api/encryption/vault');
  let v = res.data;
  let {reload} = res;
  let open = !!v?.lock.open;
  useKeptOpen(open);
  // (it locks itself)
  useEffect(() => {
    if (!open) {
      return;
    }
    let t = setInterval(reload, 15000);
    return () => clearInterval(t);
  }, [open, reload]);
  if (!res.error && !v?.ready && !v?.items.length && !v?.lock.on) {
    return null;
  }
  return (
    <Section title="Vault"
      description="Files you moved out of your own folders, locked so that only Fusion opens them. They're part of your backups. To move one in, open its page and choose Move to the vault.">
      {res.error && <ErrorNote error={res.error} onRetry={res.reload} />}
      {v && <OwnLock v={v} onChanged={res.reload} />}
      {v && !v.items.length && !v.hidden.length && (!v.lock.on || v.lock.open) && <span className={quiet}>Nothing is in the vault yet.</span>}
      {!!v?.items.length && (
        <ul className={list}>
          {v.items.map(i => {
            let name = i.name || i.was.split(/[\\/]/).pop() || i.id;
            let href = i.id.startsWith('m') ? `/file/${i.id.slice(1)}` : `/resource/${i.id}`;
            return (
              <li key={i.id} className={line}>
                <div className={style({minWidth: 0})}>
                  <a className={title} href={href} onClick={e => {
                    if (e.button === 0 && !e.metaKey && !e.ctrlKey) {
                      e.preventDefault();
                      navigate(href);
                    }
                  }}>{name}</a>
                  <div className={style({font: 'ui-sm', color: 'neutral-subdued'})}>
                    {[i.size != null ? size(i.size) : '', `moved in ${date(i.at)}`, i.copies ? `${plural(i.copies, 'copy', 'copies')} in the default store from before` : '',
                      i.left ? 'the readable original is still there; Fusion deletes it when it starts next' : ''].filter(Boolean).join(' · ')}
                  </div>
                </div>
                <TakeOut id={i.id} name={name} was={i.was} small onEnd={res.reload} />
              </li>
            );
          })}
        </ul>
      )}
    </Section>
  );
}
