// The keys of the mail page, the ones Gmail has.
import {Button, ButtonGroup, Content, Dialog, DialogContainer, Heading} from '@react-spectrum/s2';

const KEYS: [string, string][] = [
  ['c', 'Write an email'], ['/', 'Search'], ['j  k', 'Next, previous'], ['o  Enter', 'Open'], ['u', 'Back to the list'], ['x', 'Select'],
  ['e', 'Archive'], ['#', 'Move to the bin'], ['!', 'It’s spam'], ['s', 'Star'], ['z', 'Snooze'], ['m', 'Mute'], ['Shift I', 'Mark as read'], ['Shift U', 'Mark as unread'],
  ['r', 'Reply'], ['a', 'Reply to all'], ['f', 'Forward'], ['Ctrl or ⌘ Enter', 'Send'], ['?', 'These keys']
];

export function Keys({onClose}: {onClose: () => void}) {
  return (
    <DialogContainer onDismiss={onClose}>
      <Dialog size="M">
        {({close}) => (
          <>
            <Heading slot="title">Keys for email</Heading>
            <Content>
              <dl className="fu-mailkeys" tabIndex={0}>
                {KEYS.map(([k, what]) => <div key={k}><dt>{k.split('  ').map(x => <kbd key={x}>{x}</kbd>)}</dt><dd>{what}</dd></div>)}
              </dl>
            </Content>
            <ButtonGroup><Button variant="secondary" onPress={close}>Close</Button></ButtonGroup>
          </>
        )}
      </Dialog>
    </DialogContainer>
  );
}
