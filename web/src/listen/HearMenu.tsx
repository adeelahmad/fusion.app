// "Listen" on a page: hear a summary of what the page is about, make a podcast of it, have its text read aloud, or talk
// about it with the AI. What was picked is said to the other page in memory (spotlight/intent), never in an address.
import {useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Content, Dialog, DialogContainer, Heading} from '@react-spectrum/s2/Dialog';
import {Menu, MenuItem, MenuTrigger} from '@react-spectrum/s2/Menu';
import {Text} from '@react-spectrum/s2/Text';
import AudioWave from '@react-spectrum/s2/icons/AudioWave';
import {useApi} from '../api';
import {ErrorNote, Loading} from '../components/Page';
import {navigate} from '../router';
import {intend} from '../spotlight/intent';
import {Listener} from './Listener';

export interface About {ref: string; name: string}

/** Talk with the AI, about some things or about anything: the microphone opens there. */
export function talkAbout(things: About[] = []) {
  intend({do: 'talk', about: JSON.stringify(things)});
  navigate('/chats');
}

function Whole({target}: {target: string}) {
  let r = useApi<{language: string | null; title: string | null; blocks: {text: string}[]}>(`/api/resources/${target}/reader?limit=2000`);
  return r.data ? <Listener auto text={r.data.blocks.map(b => b.text).join('\n\n')} title={r.data.title || ''} lang={r.data.language} />
    : r.error ? <ErrorNote error={r.error} onRetry={r.reload} /> : <Loading />;
}

export function HearMenu({target, name, text}: {
  /** m12, x12, c4, v5 or e6. */
  target: string; name: string;
  /** It's a text that can be read aloud as it is. */
  text?: boolean;
}) {
  let [reading, setReading] = useState(false);
  return (
    <>
      <MenuTrigger>
        <ActionButton><AudioWave /><Text>Listen</Text></ActionButton>
        <Menu onAction={k => {
          if (k === 'read') {
            setReading(true);
          } else if (k === 'talk') {
            talkAbout([{ref: target, name}]);
          } else {
            intend({do: 'make', as: String(k), ref: target, name});
            navigate('/make');
          }
        }}>
          <MenuItem id="summary"><Text slot="label">Hear a summary</Text><Text slot="description">Written and read aloud in a few minutes</Text></MenuItem>
          {text && <MenuItem id="read"><Text slot="label">Read it aloud</Text><Text slot="description">All of it, from the sentence you press</Text></MenuItem>}
          <MenuItem id="episode"><Text slot="label">Make a podcast about it</Text><Text slot="description">Up to four hosts talk it through</Text></MenuItem>
          <MenuItem id="talk"><Text slot="label">Talk about it</Text><Text slot="description">Ask the AI by voice, and hear it answer</Text></MenuItem>
        </Menu>
      </MenuTrigger>
      <DialogContainer onDismiss={() => setReading(false)}>
        {reading && (
          <Dialog size="XL" isDismissible>
            <Heading slot="title">{name}</Heading>
            <Content><Whole target={target} /></Content>
          </Dialog>
        )}
      </DialogContainer>
    </>
  );
}
