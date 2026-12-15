// The keys a training plugin still needs, asked for on the Fine-tune page itself (no trip to Settings › Plugins),
// and saved when Train or Start is pressed; then the price, confirmed before anything that costs money starts.
// The server lists what's missing as each place's `needs` (rust/app/src/plugin.rs `needs`).
import {useState} from 'react';
import {AlertDialog} from '@react-spectrum/s2/AlertDialog';
import {DialogContainer} from '@react-spectrum/s2/Dialog';
import {Link} from '@react-spectrum/s2/Link';
import {TextField} from '@react-spectrum/s2/TextField';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {put} from '../api';

export type Need = {key: string; label: string; secret: boolean};
export type Place = {where: string; id: string; name?: string; needs?: Need[]};

/** Where each provider makes its key (one click fewer than finding the page). */
const GET_KEY: Record<string, string> = {
  runpod: 'https://www.runpod.io/console/user/settings',
  openai: 'https://platform.openai.com/api-keys',
  lambda: 'https://cloud.lambda.ai/api-keys',
  aws: 'https://console.aws.amazon.com/iam/home#/security_credentials',
  azure: 'https://portal.azure.com/#view/Microsoft_AAD_RegisteredApps/ApplicationsListBlade',
};

/** What's typed into the key fields, per plugin and setting. */
export function useKeys() {
  let [values, setValues] = useState<Record<string, Record<string, string>>>({});
  let set = (id: string, key: string, v: string) => setValues(all => ({...all, [id]: {...all[id], [key]: v}}));
  /** Saves what `place` needs, or throws saying what's still missing. Nothing is sent when it needs nothing. */
  let save = async (place: Place) => {
    let needs = place.needs || [];
    if (needs.length === 0) {
      return;
    }
    let mine = values[place.id] || {};
    let missing = needs.filter(n => !(mine[n.key] || '').trim());
    if (missing.length > 0) {
      throw new Error(`Paste ${missing.map(n => shortLabel(n.label)).join(', ')} for ${place.name || place.id} first`);
    }
    let body: Record<string, string> = {};
    for (let n of needs) {
      body[n.key] = mine[n.key].trim();
    }
    await put(`/api/plugins/${encodeURIComponent(place.id)}/settings`, body);
  };
  return {values, set, save};
}

/** A setting's label without its explanation in brackets: "RunPod API key". */
export function shortLabel(label: string) {
  return label.replace(/\s*\(.*\)\s*$/, '');
}

/** The fields for what a plugin still needs (nothing when it's all set). */
export function KeyFields({place, keys}: {place: Place; keys: ReturnType<typeof useKeys>}) {
  let needs = place.needs || [];
  if (needs.length === 0) {
    return null;
  }
  let link = GET_KEY[place.id];
  return (
    <div style={{display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end', marginBlock: 6}}>
      {needs.map(n => (
        <TextField key={n.key} label={shortLabel(n.label)} type={n.secret ? 'password' : 'text'}
          value={keys.values[place.id]?.[n.key] || ''} onChange={v => keys.set(place.id, n.key, v)}
          description={n.label !== shortLabel(n.label) ? n.label.slice(shortLabel(n.label).length).trim().replace(/^\(|\)$/g, '') : undefined}
          styles={style({width: 280})} />
      ))}
      <div className="fu-secdesc">
        {place.name || place.id} needs {needs.length === 1 ? 'this' : 'these'} once: saved when you start, kept in your
        keychain.{link && <> <Link href={link} target="_blank">Get a key</Link></>}
      </div>
    </div>
  );
}

/** The price, asked before a run that costs money starts. */
export type Confirm = {title: string; price: string; go: () => void} | null;

export function PriceConfirm({confirm, onClose}: {confirm: Confirm; onClose: () => void}) {
  return (
    <DialogContainer onDismiss={onClose}>
      {confirm && (
        <AlertDialog variant="confirmation" title={confirm.title} primaryActionLabel="Start" cancelLabel="Cancel"
          onPrimaryAction={confirm.go}>
          {confirm.price} It stops itself at that limit, and starts only if it fits your AI budget (Settings › AI spend).
        </AlertDialog>
      )}
    </DialogContainer>
  );
}
