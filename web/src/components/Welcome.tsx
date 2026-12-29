// The first-run screen: shown on the Dashboard while the catalogue is empty. It offers the built-in demo (invented
// meetings in a namespace of their own, so nothing of the user's is touched), adding a folder, or neither.
import {useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {post} from '../api';
import {navigate} from '../router';
import {switchTo} from './NamespaceSwitcher';
import {Section} from './Page';
import {KeptIn} from '../storage/HomePlace';

const KEY = 'fusion.welcome.dismissed';

export function welcomeDismissed() {
  try {
    return localStorage.getItem(KEY) === '1';
  } catch {
    return false;
  }
}

export function Welcome({onDismiss}: {onDismiss: () => void}) {
  let [busy, setBusy] = useState(false);
  let demo = async () => {
    setBusy(true);
    try {
      let r = await post<{id: string; recordings: number}>('/api/demo', {open: false});
      await switchTo(r.id, 'Demo');
    } catch (e) {
      ToastQueue.negative(`The demo didn't load: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setBusy(false);
    }
  };
  let dismiss = () => {
    try {
      localStorage.setItem(KEY, '1');
    } catch {
      // private mode: it shows again next time, which is fine
    }
    onDismiss();
  };
  return (
    <Section attn="high" title="Welcome to Fusion" description="A platform for building AI that learns from your life, on infrastructure you control. Nothing is in it yet: try it on an invented family’s files first, or point it at your own recordings.">
      <ol className="fu-welcome">
        <li><b>Try everything.</b> A guided session on an invented family’s calls, email, photos and papers, in a
          namespace of its own. Your own data is never mixed in, and one press deletes it.</li>
        <li><b>Or look around the demo.</b> Six short invented meetings, already transcribed, with speakers named, open in a
          namespace of their own called Demo. Your own data is never mixed in, and you can switch back or delete it
          at any time from its circle at the foot of the side bar (on a phone, from its name at the top).</li>
        <li><b>Add a folder.</b> Fusion watches it and transcribes what's in it on this computer. It's free, with no account and
          no key. The first time, it downloads the models your computer needs, which can take a while.</li>
      </ol>
      <div style={{display: 'flex', gap: 8, flexWrap: 'wrap'}}>
        <Button variant="accent" autoFocus onPress={() => navigate('/try')}>Try everything</Button>
        <Button variant="secondary" isPending={busy} onPress={demo}>Explore the demo</Button>
        <Button variant="secondary" onPress={() => navigate('/watch')}>Add a folder</Button>
        <Button variant="secondary" fillStyle="outline" onPress={dismiss}>Not now</Button>
      </div>
      <KeptIn />
    </Section>
  );
}
