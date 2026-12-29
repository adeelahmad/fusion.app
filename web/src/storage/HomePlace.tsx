// Settings › Storage: where Fusion keeps everything (moving it to another folder or drive, ADR-188), and the one limit
// on all of it with what uses what.
import {useEffect, useState} from 'react';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {Content} from '@react-spectrum/s2/Content';
import {DialogContainer, DialogTrigger} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {Link} from '@react-spectrum/s2/Link';
import {Meter} from '@react-spectrum/s2/Meter';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {ProgressBar} from '@react-spectrum/s2/ProgressBar';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post, put, useApi} from '../api';
import {dateTime, size} from '../format';
import {ErrorNote, Section} from '../components/Page';

interface Moving {to: string; drive: string; rename: boolean; stage: 'copying' | 'ready' | 'stopped'; error: string; done: number; total: number}
interface Old {path: string; at: number; bytes: number; there: boolean}
interface Home {address: string; folder: string; moved: boolean; missing: boolean; free: number | null; moving: Moving | null; old: Old[]; drives: Drive[]}
interface Plan {to: string; rename: boolean; bytes: number; free: number | null; drive: string}
interface Drive {name: string; folder: string; free: number | null}

/** What can be asked of the move. */
const DOES = {check: '/api/home/check', move: '/api/home/move', finish: '/api/home/finish', stop: '/api/home/stop', 'forget-old': '/api/home/forget-old'};

const small = style({font: 'body-sm', color: 'neutral-subdued', overflowWrap: 'anywhere'});
const column = style({display: 'flex', flexDirection: 'column', gap: 12, maxWidth: 640});
const row = style({display: 'flex', gap: 8, alignItems: 'end', flexWrap: 'wrap'});

/** On the first screen: where everything is kept, and the way to have it elsewhere from the start. */
export function KeptIn() {
  let h = useApi<Home>('/api/home').data;
  if (!h) {
    return null;
  }
  return (
    <span className={small}>
      {`Fusion keeps its own files in ${h.folder}. `}
      <Link href="/storage">Keep them somewhere else, or set a limit</Link>
    </span>
  );
}

export function HomePlace() {
  let res = useApi<Home>('/api/home');
  let [folder, setFolder] = useState('');
  let [plan, setPlan] = useState<Plan | null>(null);
  let [busy, setBusy] = useState('');
  let h = res.data;
  let moving = h?.moving;
  let copying = moving?.stage === 'copying' || moving?.stage === 'ready' && !moving.error;
  useEffect(() => {
    if (!copying) {
      return;
    }
    let t = window.setInterval(res.reload, 2000);
    return () => clearInterval(t);
  }, [copying, res.reload]);
  let does = async (what: keyof typeof DOES, body: unknown, after?: (d: any) => void) => {
    setBusy(what);
    try {
      let d = await post(DOES[what], body);
      after ? after(d) : res.setData(d);
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy('');
    }
  };
  let check = (to: string) => does('check', {folder: to}, setPlan);
  return (
    <Section title="Where Fusion keeps everything" description="Its databases, settings, models and the files it makes are in one folder. It can be on another drive: Fusion copies and checks every file, switches, and keeps the old folder until you delete it. Your own recordings, photos and documents stay where they are.">
      {res.error && <ErrorNote error={res.error} onRetry={res.reload} />}
      {h && (
        <div className={column}>
          <span className={style({font: 'body', overflowWrap: 'anywhere'})}>{h.folder}{h.free != null && `, ${size(h.free)} free there`}</span>
          {h.moved && <span className={small}>{`Programs still find it at ${h.address}, which points there.`}</span>}
          {moving
            ? <MoveNow m={moving} busy={busy} does={does} />
            : (
              <>
                <form className={row} onSubmit={e => { e.preventDefault(); check(folder); }}>
                  <TextField label="Move it to" description="An empty or new folder, on any drive connected to this computer" value={folder} onChange={setFolder} styles={style({width: 320})} />
                  <Button type="submit" variant="secondary" isDisabled={!folder.trim()} isPending={busy === 'check'}>Check this folder</Button>
                </form>
                {h.drives.length > 0 && (
                  <div className={style({display: 'flex', gap: 8, flexWrap: 'wrap'})}>
                    {h.drives.map(d => (
                      <ActionButton key={d.folder} size="S" onPress={() => { setFolder(d.folder); check(d.folder); }}>
                        <Text>{`${d.name}${d.free != null ? `, ${size(d.free)} free` : ''}`}</Text>
                      </ActionButton>
                    ))}
                  </div>
                )}
                {h.moved && <div><Button variant="secondary" fillStyle="outline" onPress={() => check(h.address)}>Move it back to its usual place</Button></div>}
              </>
            )}
          {h.old.map(o => <OldFolder key={o.path} o={o} busy={busy === 'forget-old'} onDelete={() => does('forget-old', {path: o.path})} />)}
        </div>
      )}
      <DialogContainer onDismiss={() => setPlan(null)}>
        {plan && (
          <AlertDialog variant="confirmation" title="Move Fusion’s folder?" primaryActionLabel="Move it" cancelLabel="Cancel"
            onPrimaryAction={() => does('move', {folder: plan.to})}>
            {plan.rename
              ? `It goes to ${plan.to}, on the same drive, so nothing is copied. Fusion restarts to do it.`
              : `${size(plan.bytes)} is copied to ${plan.to}${plan.free != null ? `, which has ${size(plan.free)} free` : ''}. You can go on working. When it's done and nothing is being transcribed, Fusion restarts by itself to copy its databases and switch. The old folder is kept. Leave the drive connected: without it, Fusion waits. Anyone who has the drive can read what isn't locked; Settings › Backups locks it.`}
          </AlertDialog>
        )}
      </DialogContainer>
    </Section>
  );
}

function MoveNow({m, busy, does}: {m: Moving; busy: string; does: (what: keyof typeof DOES, body: unknown) => void}) {
  let stop = <Button variant="secondary" isPending={busy === 'stop'} onPress={() => does('stop', {})}>Stop the move</Button>;
  if (m.error || m.stage === 'stopped') {
    return (
      <InlineAlert variant="notice">
        <Heading>The move stopped</Heading>
        <Content>
          <div className={column}>
            <span>{`${m.error ? `${m.error}. ` : ''}Fusion's folder is still where it was, and nothing in it changed. What was copied to ${m.to} is used again when you go on.`}</span>
            <div className={row}>
              {m.stage === 'ready'
                ? <Button variant="accent" isPending={busy === 'finish'} onPress={() => does('finish', {})}>Restart and finish</Button>
                : <Button variant="accent" isPending={busy === 'move'} onPress={() => does('move', {})}>Go on</Button>}
              {stop}
            </div>
          </div>
        </Content>
      </InlineAlert>
    );
  }
  let ready = m.stage === 'ready';
  return (
    <div className={column}>
      <ProgressBar label={`Moving to ${m.to}`} isIndeterminate={!m.total} value={m.total ? Math.min(100, m.done / m.total * 100) : 0}
        valueLabel={m.total ? `${size(m.done)} of ${size(m.total)}` : undefined} styles={style({width: 'full'})} />
      <span className={small}>{ready
        ? 'The files are copied. Fusion restarts by itself once nothing is being transcribed, to copy the databases and switch.'
        : 'You can go on working while it copies.'}</span>
      <div className={row}>
        {ready && <Button variant="accent" isPending={busy === 'finish'} onPress={() => does('finish', {})}>Finish now</Button>}
        {stop}
      </div>
    </div>
  );
}

function OldFolder({o, busy, onDelete}: {o: Old; busy: boolean; onDelete: () => void}) {
  return (
    <InlineAlert variant="informative">
      <Heading>The old folder is still there</Heading>
      <Content>
        <div className={column}>
          <span>{`${o.path} takes ${size(o.bytes)}. It's as it was when Fusion moved, on ${dateTime(o.at)}. Delete it once you've seen that everything is in the new place.`}</span>
          {o.there
            ? (
              <div>
                <DialogTrigger>
                  <Button variant="negative" isPending={busy}>Delete the old folder</Button>
                  <AlertDialog variant="destructive" title="Delete the old folder?" primaryActionLabel="Delete" cancelLabel="Cancel" onPrimaryAction={onDelete}>
                    {`${o.path} is deleted for good. Fusion doesn't use it any more.`}
                  </AlertDialog>
                </DialogTrigger>
              </div>
            )
            : <span>Its drive isn't connected now.</span>}
        </div>
      </Content>
    </InlineAlert>
  );
}

interface Whole {total_gb: number; limit: number | null; used: number; full: boolean; groups: {name: string; label: string; bytes: number}[]}

/** One limit on everything, and what uses what. */
export function WhatItUses() {
  let res = useApi<{total: Whole}>('/api/storage/local');
  let [gb, setGb] = useState<number | null>(null);
  let [busy, setBusy] = useState(false);
  let t = res.data?.total;
  if (res.error) {
    return <Section title="What Fusion uses"><ErrorNote error={res.error} onRetry={res.reload} /></Section>;
  }
  if (!t) {
    return null;
  }
  let value = gb ?? t.total_gb;
  let save = async () => {
    setBusy(true);
    try {
      await put('/api/storage/local', {total_gb: value});
      ToastQueue.positive(value ? `Fusion takes ${value} GB at most` : 'No limit', {timeout: 3000});
      setGb(null);
      res.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  let pct = t.limit ? Math.min(100, t.used / t.limit * 100) : 0;
  return (
    <Section title="What Fusion uses" description="Everything in Fusion's folder counts: databases, models, email, copies, all of it. At the limit it first clears what can be made or fetched again, then stops taking in new things and says so. It never deletes anything of yours.">
      <div className={column}>
        {t.limit
          ? <Meter label="Used" value={pct} variant={t.full ? 'negative' : pct > 90 ? 'notice' : 'informative'} valueLabel={`${size(t.used)} of ${size(t.limit)}`} styles={style({width: 'full'})} />
          : <span className={style({font: 'body'})}>{`${size(t.used)} used. No limit set.`}</span>}
        {t.full && (
          <InlineAlert variant="negative">
            <Heading>Fusion has reached its limit</Heading>
            <Content>New recordings, email and files wait until there's room. Raise the limit, delete something from the list below, or move Fusion's folder to a bigger drive.</Content>
          </InlineAlert>
        )}
        <form className={row} onSubmit={e => { e.preventDefault(); save(); }}>
          <NumberField label="The most it may take (GB, 0 for no limit)" value={value} onChange={v => setGb(Number.isFinite(v) ? v : 0)} minValue={0} step={1} />
          <Button type="submit" variant="accent" isPending={busy}>Save limit</Button>
        </form>
        <ul className={style({display: 'flex', flexDirection: 'column', gap: 4, font: 'body-sm', margin: 0, padding: 0, listStyleType: 'none'})}>
          {t.groups.map(g => (
            <li key={g.name} className={style({display: 'flex', justifyContent: 'space-between', gap: 12})}>
              <span>{g.label}</span><span className={style({color: 'neutral-subdued'})}>{size(g.bytes)}</span>
            </li>
          ))}
        </ul>
      </div>
    </Section>
  );
}
