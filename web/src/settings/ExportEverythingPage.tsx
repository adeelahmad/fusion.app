// Settings › Export everything: all of the library in one folder, in formats other apps open (ADR-219).
import {useEffect, useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {Button} from '@react-spectrum/s2/Button';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {Content} from '@react-spectrum/s2/Content';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {Link} from '@react-spectrum/s2/Link';
import {ProgressBar} from '@react-spectrum/s2/ProgressBar';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post, useApi} from '../api';
import {useJob} from '../jobs';
import {dateTime, size} from '../format';
import {ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';

interface Part {id: string; name: string; about: string; off: string | null}
interface Sizes {kept: number; kept_files: number; own: number; own_files: number; email: number; models: number; databases: number}
interface Asked {to: string; without: string[]; with: string[]; own_files: boolean}
interface Last {folder: string; to: string; state: 'done' | 'stopped' | 'failed'; wanted: Asked; started: string; finished?: string; files?: number; bytes?: number; missing?: number; error?: string}
interface Everything {parts: Part[]; sizes: Sizes; places: {path: string; free: number | null}[]; locked: boolean; vault_locked: number; space: string; last: Last | null; job: string | null}

const column = style({display: 'flex', flexDirection: 'column', gap: 16, maxWidth: 640});
const row = style({display: 'flex', gap: 8, flexWrap: 'wrap', alignItems: 'center'});
const small = style({font: 'body-sm', color: 'neutral-subdued', overflowWrap: 'anywhere'});
const parts = style({display: 'flex', flexDirection: 'column', gap: 12});
const part = style({display: 'flex', flexDirection: 'column', gap: 4});
/** Under a checkbox's words, not its box. */
const under = style({font: 'body-sm', color: 'neutral-subdued', marginStart: 24});

const count = (n: number, one: string, many: string) => `${n.toLocaleString()} ${n === 1 ? one : many}`;
const nameOf = (path: string) => path.split(/[/\\]/).filter(Boolean).pop() || path;

/** About how big it is: the parts that have a size of any note. */
function weight(s: Sizes, off: Set<string>, own: boolean): number {
  let of = (id: string, n: number) => off.has(id) ? 0 : n;
  return of('files', s.kept + (own ? s.own : 0)) + of('email', s.email) + of('models', s.models) + of('databases', s.databases);
}

export default function ExportEverythingPage() {
  let res = useApi<Everything>('/api/everything');
  let job = useJob(() => res.reload());
  let [to, setTo] = useState('');
  let [off, setOff] = useState<Set<string> | null>(null);
  let [own, setOwn] = useState(true);
  let [asking, setAsking] = useState<Asked | null>(null);
  let d = res.data;
  let running = d?.job;
  let {follow, id: following} = job;
  // (one that was running when the page opened)
  useEffect(() => {
    if (running && running !== following) {
      follow(running);
    }
  }, [running, following, follow]);
  let left = off || new Set(d?.parts.filter(p => p.off).map(p => p.id));
  let turn = (id: string, on: boolean) => {
    let next = new Set(left);
    on ? next.delete(id) : next.add(id);
    setOff(next);
  };
  let asked = (): Asked => ({
    to: to.trim(),
    without: d!.parts.filter(p => !p.off && left.has(p.id)).map(p => p.id),
    with: d!.parts.filter(p => p.off && !left.has(p.id)).map(p => p.id),
    own_files: own
  });
  let begin = (a: Asked) => job.start(() => post('/api/everything', {...a, readable: true}));
  let last = d?.last;
  let pct = job.progress && job.progress.total ? Math.min(100, job.progress.done / job.progress.total * 100) : 0;
  return (
    <Page width="reading">
      <PageHeader title="Export everything" description="Copy your whole library to a folder or a drive, in formats other apps open. Nothing in Fusion changes, and none of what comes out needs Fusion." />
      {res.error && <ErrorNote error={res.error} onRetry={res.reload} />}
      {!d && !res.error && <Loading label="Adding up what there is" />}
      {d && job.running && (
        <Section title="Exporting">
          <div className={column}>
            <ProgressBar label={job.label || 'Starting'} isIndeterminate={!job.progress} value={pct}
              valueLabel={job.progress ? `${size(job.progress.done)} of ${size(job.progress.total)}` : undefined} styles={style({width: 'full'})} />
            <span className={small}>You can go on working, and leave this page.</span>
            <div><Button variant="secondary" onPress={() => { void post('/api/everything/stop', {}); }}>Stop the export</Button></div>
          </div>
        </Section>
      )}
      {d && !job.running && (
        <>
          {job.error && <ErrorNote error={job.error} />}
          {last && <LastOne last={last} onGoOn={() => setAsking(last!.wanted)} quiet={!!job.error} />}
          <Section title="Where to">
            <form className={column} onSubmit={e => { e.preventDefault(); if (to.trim()) { setAsking(asked()); } }}>
              <TextField label="Folder" description="On a drive connected to this computer, outside the folders Fusion watches. The export gets a folder of its own in it."
                value={to} onChange={setTo} autoFocus styles={style({width: 'full'})} />
              {d.places.length > 0 && (
                <div className={row}>
                  {d.places.map(p => (
                    <ActionButton key={p.path} size="S" onPress={() => setTo(p.path)}>
                      <Text>{`${nameOf(p.path)}${p.free != null ? `, ${size(p.free)} free` : ''}`}</Text>
                    </ActionButton>
                  ))}
                </div>
              )}
              {d.sizes.own_files > 0 && !left.has('files') && (
                <div className={part}>
                  <Checkbox isSelected={own} onChange={setOwn}>Copy the files in my own folders too</Checkbox>
                  <span className={under}>{`${count(d.sizes.own_files, 'file', 'files')}, ${size(d.sizes.own)}. Without them, the export says where each one is.${d.sizes.kept_files > 0 ? ` What only Fusion has (${count(d.sizes.kept_files, 'file', 'files')}, ${size(d.sizes.kept)}) is always copied.` : ''}`}</span>
                </div>
              )}
              {d.vault_locked > 0 && !left.has('files') && (
                <InlineAlert variant="notice">
                  <Heading>Your private vault is locked</Heading>
                  <Content>{`The ${d.vault_locked === 1 ? 'file' : `${d.vault_locked.toLocaleString()} files`} in it won’t be in the export. To have ${d.vault_locked === 1 ? 'it' : 'them'} too, open the vault in `}<Link href="/system/backups">Backups</Link>{' first.'}</Content>
                </InlineAlert>
              )}
              <div className={row}>
                <Button type="submit" variant="accent" isDisabled={!to.trim()}>Export everything</Button>
                <span className={small}>{`About ${size(weight(d.sizes, left, own))}${d.space ? `, from ${d.space}. Each namespace is exported on its own` : ''}`}</span>
              </div>
            </form>
          </Section>
          <Section title="What's in it" description="Everything is, unless you turn it off.">
            <div className={parts}>
              {d.parts.map(p => (
                <div key={p.id} className={part}>
                  <Checkbox isSelected={!left.has(p.id)} onChange={on => turn(p.id, on)}>{p.name}</Checkbox>
                  <span className={under}>{p.about}{p.off && ` ${p.off}`}</span>
                </div>
              ))}
              <span className={small}>Never in it: passwords, keys, sign-ins, links you shared, and the trash. To move Fusion itself to another computer, use <Link href="/system/backups">Backups</Link>.</span>
            </div>
          </Section>
        </>
      )}
      <DialogContainer onDismiss={() => setAsking(null)}>
        {asking && d && (
          <AlertDialog variant="warning" title={d.locked ? 'The export won’t be locked' : 'Anyone who gets the export can read it'} primaryActionLabel="Export everything" cancelLabel="Cancel"
            onPrimaryAction={() => void begin(asking!)}>
            {`${d.locked ? 'Your library is locked, but the copy has to be readable for other apps to open it. Anyone' : 'Anyone'} who gets that folder or drive can read your email, notes${d.vault_locked ? ' and documents with their numbers' : ', documents with their numbers, and what’s in your private vault'}. Keep it somewhere safe, and delete it when you’re done with it.`}
          </AlertDialog>
        )}
      </DialogContainer>
    </Page>
  );
}

/** How the last one ended. */
function LastOne({last, onGoOn, quiet}: {last: Last; onGoOn: () => void; quiet: boolean}) {
  if (last.state === 'done') {
    let missing = last.missing || 0;
    return (
      <InlineAlert variant={missing ? 'notice' : 'positive'}>
        <Heading>{missing ? `Exported, but ${count(missing, 'thing is', 'things are')} missing` : 'Everything was exported'}</Heading>
        <Content>
          <div className={part}>
            <span className={style({overflowWrap: 'anywhere'})}>{`${count(last.files || 0, 'file', 'files')}, ${size(last.bytes)}, on ${dateTime(last.finished)}, in ${last.folder}.`}</span>
            <span>{`Open “Start here.html” there to see what’s in it.${missing ? ' “What’s missing.csv” says what couldn’t be copied, and why.' : ''}`}</span>
          </div>
        </Content>
      </InlineAlert>
    );
  }
  return (
    <InlineAlert variant="notice">
      <Heading>The last export stopped</Heading>
      <Content>
        <div className={column}>
          {last.error && !quiet && <span>{last.error}</span>}
          <span className={style({overflowWrap: 'anywhere'})}>{`What was copied is in ${last.folder}. Go on from there, or delete that folder and start again.`}</span>
          <div><Button variant="secondary" onPress={onGoOn}>Go on</Button></div>
        </div>
      </Content>
    </InlineAlert>
  );
}
