// The private vault (ADR-150): moving a file of your own in, where it's locked, and out again. The button is on the
// file's page, the list on System › Backups.
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Text} from '@react-spectrum/s2/Text';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Lock from '@react-spectrum/s2/icons/Lock';
import LockOpen from '@react-spectrum/s2/icons/LockOpen';
import {post, useApi} from '../api';
import {date, plural, size} from '../format';
import {runInBackground} from '../jobs';
import {navigate} from '../router';
import {ErrorNote, Section} from './Page';

interface Item {id: string; name: string; was: string; size: number | null; at: number; left: boolean; copies: number}
interface Vault {ready: boolean; items: Item[]}

const quiet = style({font: 'body', color: 'neutral-subdued'});
const list = style({listStyleType: 'none', margin: 0, padding: 0, display: 'flex', flexDirection: 'column', gap: 12});
const line = style({display: 'flex', gap: 12, alignItems: 'center', justifyContent: 'space-between'});
const title = style({font: 'body', color: 'neutral'});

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
      <ActionButton size={small ? 'S' : 'M'} aria-label={`Take ${name} out of the vault`}><LockOpen /><Text>Take out</Text></ActionButton>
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

/** What's in the vault. */
export function VaultSection() {
  let res = useApi<Vault>('/api/encryption/vault');
  let v = res.data;
  if (!res.error && !v?.ready && !v?.items.length) {
    return null;
  }
  return (
    <Section title="Vault"
      description="Files you moved out of your own folders, locked so that only Fusion opens them. They're part of your backups. To move one in, open its page and choose Move to the vault.">
      {res.error && <ErrorNote error={res.error} onRetry={res.reload} />}
      {v && !v.items.length && <span className={quiet}>Nothing is in the vault yet.</span>}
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
