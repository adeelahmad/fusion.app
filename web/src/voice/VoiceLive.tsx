// What the microphone is doing, said plainly above the composer (ADR-155): that it's on, that it hears you, and your
// words as they're understood. Nothing shows while it's off.
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {Text} from '@react-spectrum/s2/Text';
import {microphoneOff, useLive, useSpeaking, useVoiceState} from './voice';

export function VoiceLive() {
  let live = useLive();
  let speaking = useSpeaking();
  let v = useVoiceState();
  if (!live.on) {
    return null;
  }
  let handsFree = v?.settings.mode === 'hands-free';
  let doing = live.phase === 'talking' ? (handsFree ? 'Listening. Pause to send.' : 'Listening. Let go, or press Send, to send.')
    : live.phase === 'hearing' ? 'Working out the last words.'
    : speaking ? (handsFree ? 'Talk to interrupt.' : 'Not listening while Fusion speaks.')
    : handsFree ? 'Waiting for you to speak.' : 'Not listening. It turns off by itself soon.';
  return (
    <div className="fu-mic" data-talking={live.phase === 'talking' || undefined}>
      <span className="fu-mic-dot" aria-hidden />
      <div className="fu-mic-text">
        <span role="status"><strong>Microphone on.</strong> {doing}</span>
        {live.words && <span className="fu-mic-words" dir="auto">{live.words}</span>}
      </div>
      <ActionButton size="S" isQuiet onPress={microphoneOff}><Text>Turn off</Text></ActionButton>
    </div>
  );
}
