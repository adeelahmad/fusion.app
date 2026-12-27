// A rail item that opens something: its icon, its word and a count when something waits.
import {ReactNode} from 'react';
import {Button} from 'react-aria-components';

export function RailButton({icon, children, label, count, onPress}: {icon: ReactNode; children: ReactNode; label: string; count?: number; onPress?: () => void}) {
  return (
    <Button className="fu-railitem" aria-label={label} onPress={onPress}>
      <span className="fu-railicon">{icon}{!!count && <span className="fu-railcount" data-n={count > 99 ? '99+' : count} aria-hidden />}</span>
      <span>{children}</span>
    </Button>
  );
}
