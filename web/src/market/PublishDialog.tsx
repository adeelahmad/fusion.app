// Publish a workflow to a registry (ADR-124): Fusion bundles the flow with the plugins it uses that aren't built
// in, checks the bundle as the registry would, and opens a pull request on GitHub as you. Once it's merged,
// everyone with that registry can install it.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {Link} from '@react-spectrum/s2/Link';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Text} from '@react-spectrum/s2/Text';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {TextField} from '@react-spectrum/s2/TextField';
import {ApiError, post, useApi} from '../api';
import {GitHubSignIn} from './MarketplacePage';

interface BundleView {kind: string; id: string; version: string; folder: string; files: {path: string; bytes: number}[]; bundled: string[]; required: string[]; warnings: string[]; bytes: number}

interface Published {pull_request?: string; number?: number; dry_run?: boolean; written?: string; bundle: BundleView; title?: string}

const ID = /^[a-z0-9][a-z0-9_-]*$/;
const VERSION = /^\d+(\.\d+){0,2}(-[0-9A-Za-z.-]+)?$/;

export function PublishDialog({flow, title}: {flow: string; title: string}) {
  let regs = useApi<{registries: {name: string; url: string}[]}>('/api/marketplace/registries');
  let gh = useApi<{signed_in: boolean}>('/api/marketplace/github');
  let [id, setId] = useState(flow.toLowerCase().replace(/[^a-z0-9_-]+/g, '-').replace(/^-+|-+$/g, ''));
  let [name, setName] = useState(title || flow);
  let [version, setVersion] = useState('1.0.0');
  let [description, setDescription] = useState('');
  let [tags, setTags] = useState('');
  let [notes, setNotes] = useState('');
  let [registry, setRegistry] = useState('official');
  let [busy, setBusy] = useState<'check' | 'send' | null>(null);
  let [error, setError] = useState<{message: string; bundle?: BundleView} | null>(null);
  let [done, setDone] = useState<Published | null>(null);

  let ok = ID.test(id) && VERSION.test(version) && name.trim() && description.trim();
  let send = async (dry: boolean) => {
    setBusy(dry ? 'check' : 'send');
    setError(null);
    try {
      let r = await post<Published>('/api/marketplace/publish', {
        kind: 'workflow', flow, id, name: name.trim(), version: version.trim(), description: description.trim(),
        tags: tags.split(',').map(t => t.trim().toLowerCase()).filter(Boolean), notes: notes.trim(), registry, dry_run: dry
      });
      setDone(r);
    } catch (e) {
      setError({message: e instanceof Error ? e.message : String(e), bundle: e instanceof ApiError ? e.data?.bundle : undefined});
    } finally {
      setBusy(null);
    }
  };

  return (
    <Dialog size="L">
      {({close}) => (
        <>
          <Heading slot="title">Publish to the marketplace</Heading>
          <Content>
            {done?.pull_request ? (
              <InlineAlert variant="positive">
                <Heading>Pull request opened</Heading>
                <Content>
                  <Text>{'Once the registry’s keepers merge it, everyone can install it. '}</Text>
                  <Link href={done.pull_request} target="_blank" rel="noreferrer">{`Pull request ${done.number}`}</Link>
                </Content>
              </InlineAlert>
            ) : (
              <div style={{display: 'flex', flexDirection: 'column', gap: 12}}>
                <Text>Fusion bundles this flow with the plugins it uses that aren’t built in, checks it, and opens a pull request on GitHub as you. Secrets stay on this computer.</Text>
                <div style={{display: 'flex', gap: 12, flexWrap: 'wrap'}}>
                  <TextField label="Name" value={name} onChange={setName} isRequired />
                  <TextField label="Id" value={id} onChange={setId} isRequired
                    validationBehavior="aria" isInvalid={!!id && !ID.test(id)} errorMessage="Lower-case letters, digits, - and _" />
                  <TextField label="Version" value={version} onChange={setVersion} isRequired
                    validationBehavior="aria" isInvalid={!VERSION.test(version)} errorMessage="Like 1.0.0" />
                </div>
                <TextArea label="What it does" value={description} onChange={setDescription} isRequired />
                <TextField label="Tags" value={tags} onChange={setTags} description="Separated by commas: meetings, notes" />
                <TextArea label="What changed (for an update)" value={notes} onChange={setNotes} />
                <Picker label="Registry" selectedKey={registry} onSelectionChange={k => setRegistry(String(k))}>
                  {(regs.data?.registries ?? [{name: 'official', url: ''}]).map(r => <PickerItem key={r.name} id={r.name}>{r.name}</PickerItem>)}
                </Picker>
                {gh.data && !gh.data.signed_in && (
                  <InlineAlert variant="notice">
                    <Heading>Sign in to GitHub first</Heading>
                    <Content><GitHubSignIn /></Content>
                  </InlineAlert>
                )}
                {done?.dry_run && (
                  <InlineAlert variant="informative">
                    <Heading>The bundle checks</Heading>
                    <Content>
                      <Text>{`${done.bundle.files.length} files, ${Math.ceil(done.bundle.bytes / 1024)} KB. `}</Text>
                      {done.bundle.bundled.length > 0 && <Text>{`Bundles ${done.bundle.bundled.join(', ')}. `}</Text>}
                      {done.bundle.required.length > 0 && <Text>{`Needs ${done.bundle.required.join(', ')}, built into Fusion. `}</Text>}
                      {done.written && <Text>{`Written to ${done.written}.`}</Text>}
                    </Content>
                  </InlineAlert>
                )}
                {(done?.bundle.warnings ?? []).map(w => (
                  <InlineAlert key={w} variant="notice"><Content>{w}</Content></InlineAlert>
                ))}
                {error && (
                  <InlineAlert variant="negative">
                    <Heading>It wasn’t published</Heading>
                    <Content>{error.message}</Content>
                  </InlineAlert>
                )}
              </div>
            )}
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>{done?.pull_request ? 'Close' : 'Cancel'}</Button>
            {!done?.pull_request && <Button variant="secondary" isDisabled={!ok} isPending={busy === 'check'} onPress={() => void send(true)}>Check the bundle</Button>}
            {!done?.pull_request && (
              <Button variant="accent" isDisabled={!ok || !gh.data?.signed_in} isPending={busy === 'send'} onPress={() => void send(false)}>Open pull request</Button>
            )}
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
