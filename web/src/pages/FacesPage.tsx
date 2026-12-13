// Faces: the people recognised in pictures (ADR-049), and the groups of lookalikes still to name. Recognition is off
// until it's turned on here; the faces stay on this computer.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Switch} from '@react-spectrum/s2/Switch';
import {Text} from '@react-spectrum/s2/Text';
import {TextField} from '@react-spectrum/s2/TextField';
import {Dialog, DialogContainer} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {Content} from '@react-spectrum/s2/Content';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Refresh from '@react-spectrum/s2/icons/Refresh';
import Delete from '@react-spectrum/s2/icons/Delete';
import {post, put, useApi} from '../api';
import {plural} from '../format';
import {Empty, ErrorNote, Page, PageHeader, Section} from '../components/Page';
import {FaceEditor} from '../people/FaceEditor';

interface Print {
  id: number;
  resource: string;
  face: string;
  image: string | null;
  person: string | null;
  how: string | null;
  score: number | null;
  group: number | null;
}

interface Person {
  name: string;
  faces: number;
  pictures: number;
  cover: Print | null;
}

interface Group {
  group: number;
  faces: number;
  pictures: number;
  cover: Print | null;
}

interface Overview {
  settings: {recognize: boolean; name_at: number; learn_at: number; group_at: number; rules?: number};
  people: Person[];
  groups: Group[];
  faces: number;
  unsure?: number;
}

const grid = style({display: 'grid', gridTemplateColumns: 'repeat(auto-fill, minmax(128px, 1fr))', gap: 16});
const tile = style({display: 'flex', flexDirection: 'column', gap: 4, alignItems: 'center', padding: 8, borderRadius: 'lg',
  backgroundColor: 'gray-50', cursor: 'pointer', borderWidth: 0, font: 'ui'});
const face = style({width: 112, height: 112, borderRadius: 'lg', objectFit: 'cover', backgroundColor: 'gray-200'});

function FaceImage({print, size = 112}: {print: Print | null; size?: number}) {
  return print?.image
    ? <img className={face} style={{width: size, height: size}} src={print.image} alt={print.person || 'a face'} loading="lazy" />
    : <div className={face} style={{width: size, height: size}} />;
}

/// A person's or a group's faces, with what can be done to them.
function FacesDialog({person, group, onChanged}: {person?: string; group?: number; onChanged: () => void}) {
  let q = person ? `person=${encodeURIComponent(person)}` : `group=${group}`;
  let res = useApi<{prints: Print[]}>(`/api/faces/prints?${q}&limit=200`);
  let [name, setName] = useState('');
  let [into, setInto] = useState('');
  let prints = res.data?.prints || [];
  let act = async (what: () => Promise<any>, said: string, close?: () => void) => {
    try {
      await what();
      ToastQueue.positive(said, {timeout: 4000});
      onChanged();
      res.reload();
      close?.();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">{person ?? `Who is this? (${plural(prints.length, 'face')})`}</Heading>
          <Content>
            <ErrorNote error={res.error} onRetry={res.reload} />
            {group !== undefined && (
              <form onSubmit={e => {
                e.preventDefault();
                if (name.trim()) {
                  act(() => post('/api/faces/name', {group, name: name.trim()}), `Named ${name.trim()}`, close);
                }
              }}>
                <TextField label="Name" value={name} onChange={setName} autoFocus styles={style({width: 'full'})}
                  description="If someone already has this name (a voice too), these faces become theirs." />
              </form>
            )}
            {person && (
              <form onSubmit={e => {
                e.preventDefault();
                if (into.trim()) {
                  act(() => post('/api/faces/merge', {from: person, into: into.trim()}), `${person}'s faces are now ${into.trim()}'s`, close);
                }
              }}>
                <TextField label="Merge into" value={into} onChange={setInto} styles={style({width: 'full'})}
                  description="Their faces become this person's (press Enter)." />
              </form>
            )}
            <div style={{marginTop: 16}}>
              <FaceEditor person={person} group={group} onChanged={() => {
                onChanged();
                res.reload();
              }} />
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="negative" fillStyle="outline" onPress={() => act(
              () => post('/api/faces/forget', person ? {person} : {group}),
              `Forgot ${plural(prints.length, 'face print')} (the pictures stay)`, close)}>
              <Delete /><Text>Forget these faces</Text>
            </Button>
            {group !== undefined && (
              <Button variant="accent" isDisabled={!name.trim()} onPress={() => act(() => post('/api/faces/name', {group, name: name.trim()}), `Named ${name.trim()}`, close)}>
                Name them
              </Button>
            )}
            <Button variant="secondary" onPress={close}>Close</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}

export default function FacesPage() {
  let res = useApi<Overview>('/api/faces');
  let [open, setOpen] = useState<{person?: string; group?: number} | null>(null);
  let [busy, setBusy] = useState(false);
  let [finding, setFinding] = useState(false);
  let [matching, setMatching] = useState(false);
  // every face Fusion matched or grouped, again by the rules in use (what you named stays)
  let matchAgain = async () => {
    setMatching(true);
    try {
      let r = await post('/api/faces/rematch');
      ToastQueue.positive(`Matched again: ${plural(r.changed ?? 0, 'face')} changed, ${plural(r.groups ?? 0, 'group')} of lookalikes`, {timeout: 6000});
      res.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setMatching(false);
    }
  };
  let old = !!res.data?.faces && (res.data?.settings.rules ?? 1) < 2;
  let on = !!res.data?.settings.recognize;
  // the faces in the videos and pictures already here: the two face flows over everything, in the background
  let findAll = async () => {
    setFinding(true);
    try {
      for (let flow of ['video-faces', 'picture-faces']) {
        await post(`/api/flows/${flow}/runs`, {scope: {by: 'all'}, backfill: true});
      }
      ToastQueue.positive('Face recognition is on: finding faces in your videos and pictures in the background (Workflows › Runs shows how far it is). New ones are done as they come in.', {timeout: 8000});
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setFinding(false);
    }
  };
  let toggle = async (recognize: boolean) => {
    try {
      await put('/api/faces/settings', {recognize});
      res.reload();
      if (recognize) {
        // turned on: the files already here too, in the background (new ones are done as they come in)
        await findAll();
      } else {
        ToastQueue.positive('Face recognition is off: no new face is printed or matched', {timeout: 6000});
      }
    } catch (e: any) {
      ToastQueue.negative(e.message);
    }
  };
  return (
    <Page>
      <PageHeader title="Faces"
        description={res.data ? `${plural(res.data.people.length, 'person', 'people')} recognised, ${plural(res.data.groups.length, 'group')} of lookalikes to name, ${plural(res.data.faces, 'face print')} in all${res.data.unsure ? `, ${res.data.unsure} too small, blurred or turned to match (each picture's page shows them)` : ''}.` : undefined}
        actions={
          <>
            <Switch isSelected={on} onChange={toggle}>Recognise faces</Switch>
            <Button variant="secondary" isPending={finding} isDisabled={!on} onPress={findAll}><Text>Find faces in my files</Text></Button>
            <Button variant="secondary" isPending={busy} isDisabled={!res.data?.faces} onPress={async () => {
              setBusy(true);
              try {
                let r = await post('/api/faces/regroup');
                ToastQueue.positive(`Grouped again: ${plural(r.groups ?? 0, 'group')}`, {timeout: 4000});
                res.reload();
              } finally {
                setBusy(false);
              }
            }}><Refresh /><Text>Group again</Text></Button>
            <Button variant="secondary" isPending={matching} isDisabled={!res.data?.faces} onPress={matchAgain}><Text>Match again</Text></Button>
          </>
        } />
      <ErrorNote error={res.error} onRetry={res.reload} />
      {old && (
        <Section label="Matched by the old rules">
          <Text>
            These faces were matched by the old rules, which compared each face with a person's single closest face
            and learnt from small or blurred ones, so some faces were taken for the wrong person. Match them again by
            the new rules: what you named stays as it is.
          </Text>
          <div style={{marginTop: 8}}>
            <Button variant="accent" isPending={matching} onPress={matchAgain}><Text>Match again now</Text></Button>
          </div>
        </Section>
      )}
      {res.data && !on && (
        <Section label="Off">
          <Text>
            Face recognition is off: nothing is printed or matched. Turned on, every new video (its keyframes) and
            picture has its faces found and matched to the people you name here, and the rest are put with their
            lookalikes; "Find faces in my files" does the same for the ones already here. Its model (39 MB) downloads
            once, and the faces never leave this computer.
          </Text>
        </Section>
      )}
      <Section title="People" label="People">
        {res.data?.people.length ? (
          <div className={grid}>
            {res.data.people.map(p => (
              <button key={p.name} className={tile} onClick={() => setOpen({person: p.name})}>
                <FaceImage print={p.cover} />
                <span className={style({fontWeight: 'bold'})}>{p.name}</span>
                <span>{plural(p.pictures, 'picture')}</span>
              </button>
            ))}
          </div>
        ) : <Empty title="No one recognised yet">Name a group of lookalikes below, and their faces are recognised from then on.</Empty>}
      </Section>
      <Section title="Lookalikes to name" label="Groups">
        {res.data?.groups.length ? (
          <div className={grid}>
            {res.data.groups.map(g => (
              <button key={g.group} className={tile} onClick={() => setOpen({group: g.group})}>
                <FaceImage print={g.cover} />
                <span>{plural(g.faces, 'face')}, {plural(g.pictures, 'picture')}</span>
              </button>
            ))}
          </div>
        ) : <Empty title="Nothing to name">{on ? 'Faces found in your videos and pictures show up here. Press "Find faces in my files" for the ones already here.' : 'Turn on "Recognise faces" to find faces in your videos and pictures.'}</Empty>}
      </Section>
      <DialogContainer onDismiss={() => setOpen(null)}>
        {open && <FacesDialog person={open.person} group={open.group} onChanged={res.reload} />}
      </DialogContainer>
    </Page>
  );
}
