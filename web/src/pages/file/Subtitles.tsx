// Subtitles made elsewhere (.srt, .vtt) as this recording's transcript: the ones beside it, or a file you pick. The
// transcript there was is kept in History.
import {useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {FileTrigger} from '@react-spectrum/s2/FileTrigger';
import {Heading} from '@react-spectrum/s2/Heading';
import {Text} from '@react-spectrum/s2/Text';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post, useApi} from '../../api';
import {plural} from '../../format';
import {Loading} from '../../components/Page';

interface Beside {name: string; lines: number; speakers: string[]; seconds: number; first: string}

const card = style({display: 'flex', gap: 12, alignItems: 'center', padding: 12, borderRadius: 'lg', borderWidth: 1, borderStyle: 'solid', borderColor: 'gray-300'});
const quiet = style({font: 'body-sm', color: 'neutral-subdued', margin: 0});

/** A file's words, whatever it was saved in: UTF-8, UTF-16, or Windows' Western code page, as many old ones are. */
async function textOf(f: File) {
  let raw = new Uint8Array(await f.arrayBuffer());
  let wide = raw[0] === 0xff && raw[1] === 0xfe ? 'utf-16le' : raw[0] === 0xfe && raw[1] === 0xff ? 'utf-16be' : null;
  if (wide) {
    return new TextDecoder(wide).decode(raw);
  }
  try {
    return new TextDecoder('utf-8', {fatal: true}).decode(raw);
  } catch {
    return new TextDecoder('windows-1252').decode(raw);
  }
}

export function Subtitles({fileId, onDone}: {fileId: number; onDone: () => void}) {
  let beside = useApi<{files: Beside[]}>(`/api/files/${fileId}/subtitles`);
  let [busy, setBusy] = useState(false);
  let [error, setError] = useState('');
  return (
    <Dialog size="M">
      {({close}) => {
        let use = async (body: {name: string; text?: string}) => {
          setBusy(true);
          setError('');
          try {
            let r = await post<{lines: number}>(`/api/files/${fileId}/subtitles`, body);
            setBusy(false);
            close();
            onDone();
            ToastQueue.positive(`${plural(r.lines, 'line')} from ${body.name}. The transcript it had is in History.`, {timeout: 8000});
          } catch (e: any) {
            setError(e.message || String(e));
            setBusy(false);
          }
        };
        return (
          <>
            <Heading slot="title">Use subtitles made elsewhere</Heading>
            <Content>
              <div className={style({display: 'flex', flexDirection: 'column', gap: 12})}>
                <p className={quiet}>A .srt or .vtt file becomes this recording’s transcript, with its times. Who speaks comes from the file, or stays as Fusion heard it. What’s here now is kept in History.</p>
                {!beside.data && !beside.error && <Loading />}
                {beside.data?.files.map(f => (
                  <div key={f.name} className={card}>
                    <div className={style({display: 'flex', flexDirection: 'column', gap: 4, flexGrow: 1, minWidth: 0})}>
                      <strong className={style({font: 'ui'})}>{f.name}</strong>
                      <span className={quiet}>{[plural(f.lines, 'line'), f.speakers.slice(0, 4).join(', ')].filter(Boolean).join(', ')}</span>
                      <span className={style({font: 'body-sm'})}>“{f.first}”</span>
                    </div>
                    <Button variant="accent" isDisabled={busy} aria-label={`Use ${f.name}`} onPress={() => void use({name: f.name})}>Use</Button>
                  </div>
                ))}
                {beside.data && !beside.data.files.length && <p className={quiet}>None are beside this recording.</p>}
                <FileTrigger acceptedFileTypes={['.srt', '.vtt', 'text/vtt', 'application/x-subrip']} onSelect={async l => {
                  let f = l?.[0];
                  if (f) {
                    await use({name: f.name, text: await textOf(f)});
                  }
                }}>
                  <ActionButton isDisabled={busy}><Text>Pick a file</Text></ActionButton>
                </FileTrigger>
                {error && <p role="alert">{error}</p>}
              </div>
            </Content>
            <ButtonGroup>
              <Button variant="secondary" onPress={close}>Cancel</Button>
            </ButtonGroup>
          </>
        );
      }}
    </Dialog>
  );
}
