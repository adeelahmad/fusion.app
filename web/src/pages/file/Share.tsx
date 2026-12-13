// Share / embed: a link to the recording (optionally at the moment you're at), the reading page, an embeddable
// player, and its IIIF manifest (signed-in, and published when the recording is public).
import {useState} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Checkbox} from '@react-spectrum/s2/Checkbox';
import {Content} from '@react-spectrum/s2/Content';
import {Dialog} from '@react-spectrum/s2/Dialog';
import {Heading} from '@react-spectrum/s2/Heading';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Copy from '@react-spectrum/s2/icons/Copy';
import {clock} from '../../format';

function Line({label, value, help}: {label: string; value: string; help?: string}) {
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
      <span className={style({font: 'detail-sm', color: 'neutral-subdued'})}>{label}</span>
      <div className={style({display: 'flex', gap: 8, alignItems: 'center'})}>
        <code className={style({font: 'code-xs', overflowWrap: 'anywhere', flexGrow: 1, backgroundColor: 'layer-1', padding: 8, borderRadius: 'default'})}>{value}</code>
        <ActionButton size="S" aria-label={`Copy: ${label}`} onPress={async () => {
          try {
            await navigator.clipboard.writeText(value);
            ToastQueue.info('Copied', {timeout: 2000});
          } catch {
            ToastQueue.negative('Copying was blocked: select it and copy');
          }
        }}><Copy /></ActionButton>
      </div>
      {help && <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>{help}</span>}
    </div>
  );
}

export function ShareDialog({fileId, time, published}: {fileId: number; time: number; published: string | null}) {
  let [at, setAt] = useState(time > 1);
  let origin = window.location.origin;
  let link = `${origin}/file/${fileId}${at ? `?t=${Math.floor(time)}` : ''}`;
  let embed = `<iframe src="${origin}/embed/${fileId}${at ? `?t=${Math.floor(time)}` : ''}" width="100%" height="420" style="border:0" allow="autoplay" title="Recording"></iframe>`;
  return (
    <Dialog size="M">
      {({close}) => (
        <>
          <Heading slot="title">Share or embed</Heading>
          <Content>
            <div className={style({display: 'flex', flexDirection: 'column', gap: 16})}>
              <Checkbox isSelected={at} onChange={setAt}>{`Start at ${clock(time)}`}</Checkbox>
              <Line label="Link" value={link} help="Opens it here for anyone signed in to this Fusion." />
              <Line label="Reading page" value={`${origin}/file/${fileId}/page`} help="Title, summary, chapters and the transcript, ready to print or save as PDF." />
              <Line label="Embed" value={embed} help="A player with the transcript, for pages on this same address (it uses your sign-in)." />
              <Line label="IIIF manifest" value={`${origin}/api/files/${fileId}/iiif`} help="For IIIF viewers that can send your sign-in." />
              {published
                ? <Line label="Published IIIF manifest" value={published} help="No sign-in: any IIIF viewer can open it." />
                : <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>Make it public (Metadata, Access) to get a manifest anyone can open.</span>}
            </div>
          </Content>
          <ButtonGroup>
            <Button variant="secondary" onPress={close}>Done</Button>
          </ButtonGroup>
        </>
      )}
    </Dialog>
  );
}
