// A GPG key, on a YubiKey too, as one more way into the backups and the archive. Fusion encrypts a recovery key of its
// own to it; the person's gpg opens that, and what it prints is typed where a recovery key goes.
import {useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog, DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Text} from '@react-spectrum/s2/Text';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post} from '../api';
import {dateTime} from '../format';

export interface GpgKey {fingerprint: string; who: string; at: number; message: string}

const column = style({display: 'flex', flexDirection: 'column', gap: 8});
const row = style({display: 'flex', gap: 8, alignItems: 'center', flexWrap: 'wrap'});

/** What to paste in a terminal: gpg asks for the key's PIN and prints the recovery key. */
const command = (k: GpgKey) => `gpg --decrypt <<'END'\n${k.message.trim()}\nEND\n`;
const short = (k: GpgKey) => (k.fingerprint.slice(-16).match(/.{4}/g) || []).join(' ');
const name = (k: GpgKey) => k.who || short(k);

function Copy({k}: {k: GpgKey}) {
  return (
    <ActionButton aria-label={`Copy the command for ${name(k)}`} onPress={() => navigator.clipboard?.writeText(command(k)).then(() => ToastQueue.positive('Copied. Paste it in a terminal', {timeout: 4000}))}>
      <Text>Copy the command</Text>
    </ActionButton>
  );
}

/** For a new computer: how to get the recovery key back out with the GPG key. */
export function GpgHint({keys}: {keys: GpgKey[]}) {
  if (!keys.length) return null;
  return (
    <div className={column}>
      <span className={style({font: 'body-sm'})}>A GPG key opens these too. Copy the command, paste it in a terminal where that key is, and type what it prints here as the recovery key.</span>
      {keys.map(k => <div key={k.fingerprint} className={row}><span className={style({font: 'body'})}>{name(k)}</span><Copy k={k} /></div>)}
    </div>
  );
}

export function GpgKeys({keys, onChanged}: {keys: GpgKey[]; onChanged: () => void}) {
  let [text, setText] = useState('');
  let [busy, setBusy] = useState(false);
  let send = async (body: {key: string} | {remove: string}, said: string) => {
    setBusy(true);
    try {
      await post('/api/backups/gpg', body);
      ToastQueue.positive(said, {timeout: 5000});
      onChanged();
      return true;
    } catch (e: any) {
      ToastQueue.negative(e.message);
      return false;
    } finally {
      setBusy(false);
    }
  };
  return (
    <div className={column}>
      {keys.map(k => (
        <div key={k.fingerprint} className={style({display: 'flex', justifyContent: 'space-between', gap: 12, alignItems: 'center', flexWrap: 'wrap'})}>
          <div className={style({display: 'flex', flexDirection: 'column', minWidth: 0})}>
            <span className={style({font: 'body'})}>{`GPG key: ${name(k)}`}</span>
            <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>{`${short(k)}, added ${dateTime(k.at)}`}</span>
          </div>
          <div className={row}>
            <Copy k={k} />
            <DialogTrigger>
              <ActionButton isDisabled={busy} aria-label={`Remove ${name(k)}`}><Text>Remove</Text></ActionButton>
              <AlertDialog variant="destructive" title="Remove this GPG key?" primaryActionLabel="Remove" cancelLabel="Cancel"
                onPrimaryAction={() => {
                  send({remove: k.fingerprint}, 'Removed');
                }}>
                It stops opening the backups at each place after its next backup.
              </AlertDialog>
            </DialogTrigger>
          </div>
        </div>
      ))}
      <div>
        <DialogTrigger>
          <Button variant="secondary" fillStyle="outline">Add a GPG key or YubiKey</Button>
          <Dialog size="M">
            {({close}) => (
              <>
                <Heading slot="title">Add a GPG key or YubiKey</Heading>
                <Content>
                  <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
                    <span>It opens the backups and a locked archive as the recovery key does. Fusion only needs the public key; keep your recovery key all the same.</span>
                    <code className={style({font: 'code-sm'})}>gpg --armor --export you@example.com</code>
                    <TextArea label="What that prints" value={text} onChange={setText} placeholder="-----BEGIN PGP PUBLIC KEY BLOCK-----" styles={style({width: 'full'})} />
                  </div>
                </Content>
                <ButtonGroup>
                  <Button variant="secondary" onPress={close}>Cancel</Button>
                  <Button variant="accent" isPending={busy} isDisabled={!text.trim()} onPress={async () => {
                    if (await send({key: text}, 'Added: each place gets it with its next backup')) {
                      setText('');
                      close();
                    }
                  }}>Add it</Button>
                </ButtonGroup>
              </>
            )}
          </Dialog>
        </DialogTrigger>
      </div>
    </div>
  );
}
