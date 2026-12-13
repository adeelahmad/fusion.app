// A collection's voice rule: its voices (picked, or everyone who speaks in its recordings) and what happens when
// one of them speaks in a recording - transcribe it (the whole recording or just their parts) or don't (the whole
// recording, or leave their parts out).
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {ComboBox, ComboBoxItem} from '@react-spectrum/s2/ComboBox';
import {Content} from '@react-spectrum/s2/Content';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {Radio, RadioGroup} from '@react-spectrum/s2/RadioGroup';
import {Tag, TagGroup} from '@react-spectrum/s2/TagGroup';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {put, useApi} from '../api';
import {Loading} from './Page';

interface Policy {action: 'none' | 'transcribe' | 'skip'; scope: 'file' | 'parts'; voices: 'chosen' | 'members'; named_only: boolean; chosen: number[]}
interface RuleView {policy: Policy; voices: {id: number; name: string; auto: number; recordings: number}[]}
interface Voice {id: number; name: string; auto: number; files: number}

const same = (a: any, b: any) => JSON.stringify(a) === JSON.stringify(b);

export function VoiceRules({collection}: {collection: number}) {
  let res = useApi<RuleView>(`/api/collections/${collection}/voices`);
  let all = useApi<{voices: Voice[]}>('/api/voices');
  let context = useApi<{only_known_voices: boolean; known_voices: string}>('/api/voice-rules');
  let [p, setP] = useState<Policy | null>(null);
  let [busy, setBusy] = useState(false);
  useEffect(() => {
    if (res.data) {
      setP(res.data.policy);
    }
  }, [res.data]);
  if (!res.data || !p) {
    return <Loading />;
  }
  let saved = res.data.policy;
  let changed = !same(p, saved);
  let set = (patch: Partial<Policy>) => setP({...p, ...patch});
  let voices = all.data?.voices || [];
  let name = (id: number) => voices.find(v => v.id === id)?.name || `voice #${id}`;
  let save = async () => {
    setBusy(true);
    try {
      await put(`/api/collections/${collection}/voices`, p);
      ToastQueue.positive('Voice rule saved: runs from now on follow it', {timeout: 4000});
      res.reload();
      context.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  let covered = res.data.voices;
  let gateOff = context.data && !context.data.only_known_voices;

  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 24, maxWidth: 760, paddingTop: 16})}>
      <span className={style({font: 'body', color: 'neutral-subdued'})}>
        What happens to a recording when one of this collection's voices speaks in it. Runs and watched folders follow it from the next recording on.
      </span>

      <section className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
        <h3 className={style({font: 'title', margin: 0})}>This collection's voices</h3>
        <RadioGroup aria-label="This collection's voices" value={p.voices} onChange={v => set({voices: v as Policy['voices']})}>
          <Radio value="chosen">People you pick</Radio>
          <Radio value="members">Everyone who speaks in its recordings</Radio>
        </RadioGroup>
        {p.voices === 'chosen' ? (
          <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
            <ComboBox label="Add someone" placeholder={voices.length ? 'A name, or Unknown N' : 'No voices yet'} styles={style({width: 320})}
              selectedKey={null} onSelectionChange={k => {
                if (k != null && !p.chosen.includes(Number(k))) {
                  set({chosen: [...p.chosen, Number(k)]});
                }
              }}>
              {voices.filter(v => !p.chosen.includes(v.id)).map(v => (
                <ComboBoxItem key={v.id} id={v.id} textValue={v.name}>{`${v.name} (${v.files} recording${v.files === 1 ? '' : 's'})`}</ComboBoxItem>
              ))}
            </ComboBox>
            {p.chosen.length > 0 ? (
              <TagGroup aria-label="Picked" onRemove={keys => set({chosen: p.chosen.filter(id => !keys.has(id))})}>
                {p.chosen.map(id => <Tag key={id} id={id}>{name(id)}</Tag>)}
              </TagGroup>
            ) : <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>No one picked yet.</span>}
            {p.chosen.some(id => voices.find(v => v.id === id)?.auto) && (
              <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>Unknown voices can change when voices are grouped again: name them to keep them here for good.</span>
            )}
          </div>
        ) : (
          <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
            <Checkbox isSelected={p.named_only} onChange={v => set({named_only: v})}>Only people you've named</Checkbox>
            {same({voices: p.voices, named_only: p.named_only}, {voices: saved.voices, named_only: saved.named_only}) ? (
              <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>
                {covered.length ? `Now: ${covered.map(v => v.name).join(', ')}` : 'No one yet: no voice in its recordings' + (p.named_only ? ' has a name' : '')}
              </span>
            ) : <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>Save to see who that is now.</span>}
          </div>
        )}
      </section>

      <section className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
        <h3 className={style({font: 'title', margin: 0})}>When one of them speaks in a recording</h3>
        <RadioGroup aria-label="When one of them speaks" value={p.action} onChange={v => set({action: v as Policy['action']})}>
          <Radio value="none">Nothing special</Radio>
          <Radio value="transcribe">Transcribe it</Radio>
          <Radio value="skip">Don't transcribe it</Radio>
        </RadioGroup>
        {p.action !== 'none' && (
          <RadioGroup aria-label="How much of it" orientation="horizontal" value={p.scope} onChange={v => set({scope: v as Policy['scope']})}>
            <Radio value="file">The whole recording</Radio>
            <Radio value="parts">{p.action === 'transcribe' ? 'Just their parts' : 'Leave their parts out'}</Radio>
          </RadioGroup>
        )}
        {p.action === 'transcribe' && (
          <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>
            These voices count as known. Where only recordings with a known voice are transcribed (Settings, or a watched folder set that way), a recording they speak in is transcribed{p.scope === 'parts' ? ', just their parts unless someone else known speaks too' : ''}. Elsewhere everything is transcribed anyway.
          </span>
        )}
        {p.action === 'transcribe' && gateOff && (
          <InlineAlert variant="notice">
            <Heading>Everything is transcribed now</Heading>
            <Content>“Only recordings with a known voice” is off in Settings and in every watched folder, so this rule only starts to matter when you turn that on.</Content>
          </InlineAlert>
        )}
        {p.action === 'skip' && (
          <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>
            {p.scope === 'file'
              ? 'A recording they speak in is catalogued with its voices, not transcribed.'
              : 'Their parts are silenced before whisper hears them, and any line still theirs is dropped.'} This applies to every run, watched folder and node, and wins over transcribe rules. Recordings already transcribed stay as they are: reprocess one to apply it there.
          </span>
        )}
      </section>

      <div className={style({display: 'flex', gap: 8})}>
        <Button variant="accent" isDisabled={!changed} isPending={busy} onPress={save}>Save</Button>
        <Button variant="secondary" isDisabled={!changed} onPress={() => setP(saved)}>Discard</Button>
      </div>
    </div>
  );
}
