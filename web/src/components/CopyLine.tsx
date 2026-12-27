// A value to copy: its label, the text and a Copy button.
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Copy from '@react-spectrum/s2/icons/Copy';

const note = style({font: 'body-xs', color: 'neutral-subdued', margin: 0});

export async function copy(text: string) {
  try {
    await navigator.clipboard.writeText(text);
    ToastQueue.info('Copied', {timeout: 2000});
  } catch {
    ToastQueue.negative('Copying was blocked: select it and copy');
  }
}

export function Line({label, value, help}: {label: string; value: string; help?: string}) {
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 4})}>
      <span className={style({font: 'detail-sm', color: 'neutral-subdued'})}>{label}</span>
      <div className={style({display: 'flex', gap: 8, alignItems: 'center'})}>
        <code className={style({font: 'code-xs', overflowWrap: 'anywhere', flexGrow: 1, backgroundColor: 'layer-1', padding: 8, borderRadius: 'default'})}>{value}</code>
        <ActionButton size="S" aria-label={`Copy: ${label}`} onPress={() => copy(value)}><Copy /></ActionButton>
      </div>
      {help && <span className={note}>{help}</span>}
    </div>
  );
}
