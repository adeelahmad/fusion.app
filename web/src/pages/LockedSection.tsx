// System › Backups › Locked databases (ADR-150): what's needed first, locking them, going back, and deleting the
// readable copies left from before. Fusion does the locking as it starts, so both restart it.
import {useEffect, useState} from 'react';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {Button} from '@react-spectrum/s2/Button';
import {Content} from '@react-spectrum/s2/Content';
import {DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {ProgressCircle} from '@react-spectrum/s2/ProgressCircle';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {get, post, useApi} from '../api';
import {ErrorNote, Section} from '../components/Page';
import {size} from '../format';

interface State {
  databases: {on: boolean; locked: number; readable: string[]; waiting: 'lock' | 'open' | null; error: string | null; missing: string[]; key_beside: boolean; old_passphrase: boolean};
  files: {state: string | null; looked: number; of: number; error: string | null};
  readable_copies: {count: number; bytes: number; suggested: boolean};
}

const quiet = style({font: 'body', color: 'neutral-subdued'});
const column = style({display: 'flex', flexDirection: 'column', gap: 12});
const row = style({display: 'flex', gap: 12, alignItems: 'end', flexWrap: 'wrap'});

/** Until Fusion answers again: a big archive takes minutes to lock. */
async function whenBack() {
  await new Promise(r => setTimeout(r, 4000));
  for (;;) {
    try {
      await get('/api/encryption');
      window.location.reload();
      return;
    } catch {
      await new Promise(r => setTimeout(r, 2000));
    }
  }
}

export function LockedSection() {
  let res = useApi<State>('/api/encryption');
  let [key, setKey] = useState('');
  let [busy, setBusy] = useState(false);
  let [changing, setChanging] = useState(false);
  let st = res.data;
  let d = st?.databases;
  let {reload} = res;
  // (while the files are being changed, the count moves)
  useEffect(() => {
    if (!st?.files.of) {
      return;
    }
    let t = setTimeout(reload, 3000);
    return () => clearTimeout(t);
  }, [st, reload]);
  let act = async (path: string, body: object, done?: string) => {
    setBusy(true);
    try {
      let r = await post<State & {restarting: boolean}>(path, body);
      if (r.restarting) {
        setChanging(true);
        void whenBack();
        return;
      }
      setKey('');
      res.reload();
      if (done) {
        ToastQueue.positive(done, {timeout: 5000});
      }
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  let lock = (yes: boolean) => act('/api/encryption/databases', {lock: yes});
  let next = d?.missing[0];
  let whole = !!d && d.locked > 0 && !d.readable.length;
  return (
    <Section title="Locked databases"
      description="Your transcripts, names, notes and chats are in Fusion's databases. Locked, nobody reads them, or the pictures and other files Fusion makes, from the disk without this computer's key. Your own recordings, photos and documents stay ordinary files you can open.">
      {res.error && !changing && <ErrorNote error={res.error} onRetry={res.reload} />}
      {changing && (
        <div className={row} role="status">
          <ProgressCircle isIndeterminate size="S" aria-label="Changing the databases" />
          <span className={quiet}>Fusion is restarting and changing its databases, one after the other. A large archive takes some minutes. This page comes back by itself.</span>
        </div>
      )}
      {d && !changing && (
        <div className={column}>
          {d.error && (
            <InlineAlert variant="notice">
              <Heading>The databases weren't all changed</Heading>
              <Content>
                <div className={column}>
                  <span>{`${d.error}. Nothing is lost, and Fusion tries again when it starts next.`}</span>
                  <div><Button variant="secondary" isPending={busy} onPress={() => act('/api/encryption/databases', {lock: null})}>Don't try again</Button></div>
                </div>
              </Content>
            </InlineAlert>
          )}
          {whole
            ? <span className={quiet}>{`Locked: all ${d.locked}. The key is on this computer, and your recovery key opens them if it's lost.`}</span>
            : <span className={quiet}>{d.locked ? `${d.locked} locked, ${d.readable.length} still readable.` : 'Readable now: anyone who can read this disk can read them.'}</span>}
          {d.key_beside && d.locked > 0 && (
            <InlineAlert variant="notice">
              <Heading>The key is in Fusion's own folder</Heading>
              <Content>Whoever copies that whole folder has the key too. Quit Fusion, run "fusion secrets os" in Terminal to move the key to this computer's key store, then open Fusion again. If there's no key store here, turn on disk encryption.</Content>
            </InlineAlert>
          )}
          {d.old_passphrase && <span className={style({font: 'body'})}>Your passphrase was set by an older Fusion. Change it above, even to the same one, and it becomes harder to guess.</span>}
          {!whole && next === 'passphrase' && <span className={style({font: 'body'})}>First pick where backups go, above, and keep the recovery key.</span>}
          {!whole && next === 'recovery' && (
            <>
              <TextField label="Type your recovery key" type="password" value={key} onChange={setKey}
                description="So it's sure you have it: with the recovery key and this computer both lost, nobody can open the archive." styles={style({maxWidth: 420})} />
              <div><Button variant="primary" isDisabled={!key.trim()} isPending={busy} onPress={() => act('/api/encryption/recovery', {recovery_key: key}, "That's the right recovery key")}>Check it</Button></div>
            </>
          )}
          {!whole && next === 'backup' && <span className={style({font: 'body'})}>Then make a backup and press Check now, above. It counts for 30 days.</span>}
          {!whole && !next && (
            <DialogTrigger>
              <Button variant="accent" isPending={busy}>{d.locked ? 'Lock the rest' : 'Lock the databases'}</Button>
              <AlertDialog variant="confirmation" title="Lock the databases?" primaryActionLabel="Lock them" cancelLabel="Cancel" onPrimaryAction={() => void lock(true)}>
                Fusion restarts, makes a locked copy of each database and compares every row before it takes the place of the readable one. The readable ones stay beside them until you delete them. A Fusion older than this one can't open locked databases.
              </AlertDialog>
            </DialogTrigger>
          )}
          {st!.files.of > 0 && <span className={quiet} role="status">{`${st!.files.state === 'open' ? 'Making the files Fusion made readable' : 'Locking the files Fusion made'}: ${st!.files.looked.toLocaleString()} of ${st!.files.of.toLocaleString()}. You can go on working.`}</span>}
          {st!.files.error && (
            <InlineAlert variant="notice">
              <Heading>Some files Fusion made weren't changed</Heading>
              <Content>{`${st!.files.error}. Fusion tries again when it starts next.`}</Content>
            </InlineAlert>
          )}
          {!!st!.readable_copies.count && (
            <div className={row}>
              <span className={quiet}>{`${st!.readable_copies.count} readable ${st!.readable_copies.count === 1 ? 'copy is' : 'copies are'} left from ${d.locked ? 'before' : 'when the databases were locked'} (${size(st!.readable_copies.bytes)}).${st!.readable_copies.suggested ? ' Everything has worked for two weeks, so they can go.' : ''}`}</span>
              {(whole || !d.locked) && (
                <DialogTrigger>
                  <Button variant={st!.readable_copies.suggested ? 'primary' : 'secondary'} size="S" isPending={busy}>Delete them</Button>
                  <AlertDialog variant="destructive" title="Delete the readable copies?" primaryActionLabel="Delete them" cancelLabel="Cancel"
                    onPrimaryAction={() => void act('/api/encryption/forget-readable', {}, 'The readable copies are deleted')}>
                    {d.locked ? "This also deletes the copies saved before updates that are readable, and Fusion then locks the pictures and other files it made before. The locked databases stay. The deleted copies can't be brought back."
                      : "These are the databases as they were just before you locked them. Fusion doesn't use them any more. The deleted copies can't be brought back."}
                  </AlertDialog>
                </DialogTrigger>
              )}
            </div>
          )}
          {d.locked > 0 && (
            <DialogTrigger>
              <Button variant="secondary" size="S" isPending={busy}>Make them readable again</Button>
              <AlertDialog variant="confirmation" title="Make the databases readable again?" primaryActionLabel="Make them readable" cancelLabel="Cancel" onPrimaryAction={() => void lock(false)}>
                Fusion restarts and unlocks its databases, then the files it made, while you work. Whoever can read this disk can read them then.
              </AlertDialog>
            </DialogTrigger>
          )}
        </div>
      )}
    </Section>
  );
}
