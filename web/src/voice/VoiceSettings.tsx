// Settings › Voice (ADR-131): how you talk to Fusion (push-to-talk or hands-free), the voice answers are spoken
// in (this computer's system voices through Fusion, or the browser's), its pace, and the speech model that
// hears you.
import {useEffect, useMemo, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {Picker, PickerItem, PickerSection, Header, Heading} from '@react-spectrum/s2/Picker';
import {Radio, RadioGroup} from '@react-spectrum/s2/RadioGroup';
import {Slider} from '@react-spectrum/s2/Slider';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextField} from '@react-spectrum/s2/TextField';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {get} from '../api';
import {MyVoice} from './MyVoice';
import {SystemVoice, VoiceSettings, VoiceState, loadVoice, saveVoice, speakReply, stopSpeaking, useSpeaking, useVoiceState} from './voice';

export const VOICE_ID = 'voice';

const okText = style({font: 'body-sm', color: 'neutral-subdued'});
const problemText = style({font: 'body-sm', color: 'negative'});

const QUALITY: Record<string, string> = {premium: ' (premium)', enhanced: ' (enhanced)', default: ''};
const SAMPLE = 'Hello. This is how Fusion answers you when you ask by voice.';

/** Languages by name, each once: "English, French and German". */
function languageNames(tags: string[]): string {
  let names = new Intl.DisplayNames(['en'], {type: 'language'});
  let all = [...new Set(tags.map(t => names.of(t.split('-')[0]) || t))].sort();
  return all.length > 1 ? `${all.slice(0, -1).join(', ')} and ${all.at(-1)}` : all[0] || '';
}

function hearingWith(v: VoiceState): string {
  if (v.settings.hearing === 'fusion' || !v.apple_here?.length) {
    return `Hearing you with ${v.hearing_model}.`;
  }
  let apple = `Hearing you with Apple’s recognition on this Mac (${languageNames(v.apple_here)})`;
  return v.hearing_model ? `${apple}, and with ${v.hearing_model} for other languages.` : `${apple}. For other languages, set a model in Settings › Speech to text › Model.`;
}

/** The browser's own voices (they arrive a moment after the page loads). */
function useBrowserVoices() {
  let [list, setList] = useState<SpeechSynthesisVoice[]>(() => (typeof speechSynthesis === 'undefined' ? [] : speechSynthesis.getVoices()));
  useEffect(() => {
    if (typeof speechSynthesis === 'undefined') {
      return;
    }
    let update = () => setList(speechSynthesis.getVoices());
    speechSynthesis.addEventListener('voiceschanged', update);
    update();
    return () => speechSynthesis.removeEventListener('voiceschanged', update);
  }, []);
  return list;
}

export function VoiceSettingsCard() {
  let v = useVoiceState();
  let speaking = useSpeaking();
  let [system, setSystem] = useState<SystemVoice[] | null>(null);
  let [own, setOwn] = useState<SystemVoice[]>([]);
  let [language, setLanguage] = useState<string | null>(null);
  let browser = useBrowserVoices();

  let loadOwn = () => get<SystemVoice[]>('/api/voice/voices?from=kokoro').then(setOwn, () => setOwn([]));

  useEffect(() => {
    loadVoice(true).catch(e => ToastQueue.negative(e?.message || 'The voice settings couldn’t be read.', {timeout: 6000}));
    get<SystemVoice[]>('/api/voice/voices').then(setSystem, () => setSystem([]));
    loadOwn();
  }, []);

  let s = v?.settings;
  let engine: VoiceSettings['engine'] = s?.engine === 'kokoro' ? 'kokoro' : s && (s.engine === 'browser' || !v?.system_voice) ? 'browser' : 'fusion';
  // voices by language, the page's own language first
  let groups = useMemo(() => {
    let items: {id: string; name: string; language: string}[] = engine !== 'browser'
      ? (engine === 'kokoro' ? own : system || []).map(x => ({id: x.id, name: `${x.name}${QUALITY[x.quality] || ''}`, language: x.language}))
      : browser.map(x => ({id: x.voiceURI, name: x.name, language: x.lang}));
    let by = new Map<string, typeof items>();
    for (let i of items) {
      by.set(i.language, [...(by.get(i.language) || []), i]);
    }
    let mine = navigator.language.split('-')[0];
    return [...by.entries()].sort(([a], [b]) => Number(!a.startsWith(mine)) - Number(!b.startsWith(mine)) || a.localeCompare(b));
  }, [engine, system, own, browser]);

  if (!v || !s) {
    return null;
  }

  let change = async (c: Partial<VoiceSettings>) => {
    try {
      await saveVoice(c);
    } catch (e: any) {
      ToastQueue.negative(e?.message || 'That wasn’t saved.', {timeout: 6000});
    }
  };

  return (
    <section id={VOICE_ID} className="fu-section" data-attn="medium" style={{scrollMarginTop: 80}}>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 2})}>
        <h2 className="fu-h2">Voice</h2>
        <span className="fu-muted">Talk in Chats and to the assistant, and hear the answers. What you say is heard on the computer Fusion runs on and never sent to Apple or anyone else; nothing you say is kept. Saved apart from the settings above (voice.json).</span>
      </div>
      <div className={style({display: 'flex', flexDirection: 'column', gap: 16, maxWidth: 560})}>
        <span className={v.hearing ? okText : problemText}>
          {v.hearing ? hearingWith(v) : v.hearing_problem}
        </span>
        {!!v.apple?.length && (
          <RadioGroup label="Who hears you" value={s.hearing} onChange={h => change({hearing: h as VoiceSettings['hearing']})}>
            <Radio value="auto">Whichever hears your language best: Apple’s recognition on this Mac for {languageNames(v.apple)}; Fusion’s own model for every other language, such as Urdu and Punjabi</Radio>
            <Radio value="fusion">Always Fusion’s own model</Radio>
          </RadioGroup>
        )}
        <RadioGroup label="How you talk" value={s.mode} onChange={m => change({mode: m as VoiceSettings['mode']})}>
          <Radio value="push-to-talk">Push to talk: hold the microphone, or Space, while you speak</Radio>
          <Radio value="hands-free">Hands-free: Fusion listens, a pause sends, and talking over an answer stops it</Radio>
        </RadioGroup>
        <Switch isSelected={s.speak_replies} onChange={on => change({speak_replies: on})}>Speak answers to questions asked by voice</Switch>
        <RadioGroup label="Voices from" value={engine} onChange={e => change({engine: e as VoiceSettings['engine'], voice: ''})}>
          <Radio value="kokoro">Fusion’s own voices, made on the computer Fusion runs on (125 to 160 MB for a language, 1.1 GB for Punjabi and Urdu; downloaded once)</Radio>
          <Radio value="fusion" isDisabled={!v.system_voice}>This computer’s system voices, through Fusion</Radio>
          <Radio value="browser">The browser’s voices</Radio>
        </RadioGroup>
        {!v.system_voice && <span className="fu-muted">The system’s voices work on macOS only. Fusion’s own voices speak English, Chinese, Hindi, Japanese, French, German, Spanish, Italian, Portuguese, Dutch, Punjabi and Urdu.</span>}
        <Picker label="Voice" placeholder={engine === 'kokoro' ? 'Heart' : 'The system’s default'} selectedKey={s.voice || null} onSelectionChange={k => change({voice: String(k ?? '')})}
          description={engine === 'fusion' ? 'More voices, and better ones, in System Settings › Accessibility › Spoken Content › System voice › Manage Voices.' : undefined}
          isDisabled={!groups.length} styles={style({width: 'full'})}>
          {groups.map(([lang, items]) => (
            <PickerSection key={lang}>
              <Header><Heading>{lang === 'mul' ? 'Your own' : lang}</Heading></Header>
              {items.map(i => <PickerItem key={i.id} id={i.id} textValue={i.name}>{i.name}</PickerItem>)}
            </PickerSection>
          ))}
        </Picker>
        <Slider label="Pace" minValue={0.5} maxValue={2} step={0.05} value={s.rate} onChangeEnd={r => change({rate: r as number})}
          formatOptions={{style: 'percent'}} styles={style({width: 'full'})} />
        <TextField label="The language you speak" description="A language code such as en, ur or pa. Empty: the transcription’s language setting, else Fusion works it out as you speak."
          value={language ?? s.language} onChange={setLanguage} onBlur={() => language !== null && change({language}).then(() => setLanguage(null))} />
        <div>
          {speaking
            ? <Button variant="secondary" onPress={() => stopSpeaking()}>Stop</Button>
            : <Button variant="secondary" onPress={() => speakReply(SAMPLE)}>Try the voice</Button>}
        </div>
        <MyVoice onChange={have => {
          loadOwn();
          if (!have && s.voice === 'mine') {
            change({voice: ''});
          }
        }} />
      </div>
    </section>
  );
}
