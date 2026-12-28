// "Set up AI": one button wherever something needs an AI model that isn't there yet. It opens Settings › AI straight
// away (/settings?section=ai), where Fusion’s own free model works with nothing filled in; a key is only for a paid one.
import {Button} from '@react-spectrum/s2/Button';
import {Text} from '@react-spectrum/s2/Text';
import MagicWand from '@react-spectrum/s2/icons/MagicWand';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {navigate} from '../router';

export const SET_UP_AI = '/settings?section=ai';

export function SetUpAIButton({size = 'S', variant = 'accent'}: {size?: 'S' | 'M'; variant?: 'accent' | 'secondary'}) {
  return <Button size={size} variant={variant} onPress={() => navigate(SET_UP_AI)}>Set up AI</Button>;
}

/** A button that has AI write something. (@react-spectrum/ai's own is too faint to read in the dark theme: 3.45:1.) */
export function AIButton({children, isDisabled, onPress}: {children: string; isDisabled?: boolean; onPress: () => void}) {
  return <Button size="S" variant="accent" isDisabled={isDisabled} onPress={onPress}><MagicWand /><Text>{children}</Text></Button>;
}

/** A line saying what needs AI, with the Set up AI button beside it. */
export function NeedsAI({children, tone = 'neutral'}: {children: React.ReactNode; tone?: 'neutral' | 'negative'}) {
  return (
    <div className={style({display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap'})}>
      <span className={tone === 'negative' ? style({font: 'body-sm', color: 'negative'}) : style({font: 'body-sm', color: 'neutral-subdued'})}>{children}</span>
      <SetUpAIButton />
    </div>
  );
}
