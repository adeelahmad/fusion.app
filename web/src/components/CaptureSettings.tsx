// Screen capture: Fusion records the screen (and the microphone, for meetings) as short video files and hands each
// to the watcher like any recording, so its sound is transcribed and its keyframes kept beside the transcript.
// Off until turned on; pause for a while; apps and window titles that stop recording while they're in front;
// old files deleted after a number of days. On a Mac with ScreenCaptureKit, private windows are cut out of the
// picture instead (recording goes on) and the computer's own sound can be recorded too (ADR-115). Saved apart from the settings above (capture.json).
import {useEffect, useState} from 'react';
import {Button} from '@react-spectrum/s2/Button';
import {ButtonGroup} from '@react-spectrum/s2/ButtonGroup';
import {Content} from '@react-spectrum/s2/Content';
import {Heading} from '@react-spectrum/s2/Heading';
import {InlineAlert} from '@react-spectrum/s2/InlineAlert';
import {NumberField} from '@react-spectrum/s2/NumberField';
import {StatusLight} from '@react-spectrum/s2/StatusLight';
import {Switch} from '@react-spectrum/s2/Switch';
import {TextArea} from '@react-spectrum/s2/TextArea';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {post, put, useApi} from '../api';
import {timeOfDay} from '../format';

interface CaptureSettingsView {
  on: boolean;
  fps: number;
  segment_min: number;
  audio: boolean;
  system_audio: boolean;
  engine: 'auto' | 'ffmpeg';
  display: number | null;
  exclude_apps: string[];
  exclude_titles: string[];
  keep_days: number;
  folder: string | null;
  source: string | null;
}

interface CaptureView {
  settings: CaptureSettingsView;
  status: {state: 'off' | 'paused' | 'excluded' | 'recording' | 'failed'; until?: number | null; because?: string; file?: string; since?: number; error?: string; left_out?: string[]};
  folder: string;
  platform: {os: string; excludes_by_title: boolean; can_tell_front_app: boolean; screencapturekit?: boolean; screencapturekit_here?: boolean; leaves_windows_out?: boolean; system_audio?: boolean};
  files: number;
}

function statusText(c: CaptureView): {variant: 'positive' | 'notice' | 'negative' | 'neutral'; text: string} {
  let s = c.status;
  switch (s.state) {
    case 'recording': {
      let so = c.files ? ` (${c.files} file${c.files === 1 ? '' : 's'} so far)` : '';
      let out = s.left_out?.length ? `, leaving out ${s.left_out.join(', ')}` : '';
      return {variant: 'positive', text: `Recording${so}${out}`};
    }
    case 'paused':
      return {variant: 'notice', text: s.until ? `Paused until ${timeOfDay(s.until)}` : 'Paused until you resume'};
    case 'excluded':
      return {variant: 'notice', text: `Not recording while ${s.because} is in front`};
    case 'failed':
      return {variant: 'negative', text: 'Not recording'};
    default:
      return {variant: 'neutral', text: 'Off'};
  }
}

const lines = (t: string) => t.split('\n').map(x => x.trim()).filter(Boolean);

export function CaptureSettings() {
  let res = useApi<CaptureView>('/api/capture');
  let c = res.data;
  let [apps, setApps] = useState('');
  let [titles, setTitles] = useState('');
  let [keep, setKeep] = useState(30);
  let [busy, setBusy] = useState(false);
  useEffect(() => {
    if (c) {
      setApps(c.settings.exclude_apps.join('\n'));
      setTitles(c.settings.exclude_titles.join('\n'));
      setKeep(c.settings.keep_days);
    }
  }, [c?.settings.exclude_apps.join('\n'), c?.settings.exclude_titles.join('\n'), c?.settings.keep_days]);
  useEffect(() => {
    let t = setInterval(res.reload, 5000);
    return () => clearInterval(t);
  }, [res.reload]);
  if (res.error) {
    return <InlineAlert variant="negative"><Heading>Screen capture</Heading><Content>{res.error.message}</Content></InlineAlert>;
  }
  if (!c) {
    return null;
  }
  let call = async (fn: () => Promise<unknown>, said?: string) => {
    setBusy(true);
    try {
      await fn();
      if (said) {
        ToastQueue.positive(said, {timeout: 2000});
      }
      res.reload();
    } catch (e: any) {
      ToastQueue.negative(e.message);
    } finally {
      setBusy(false);
    }
  };
  let save = (patch: Partial<CaptureSettingsView>) => call(() => put('/api/capture', patch), 'Saved');
  let st = statusText(c);
  let s = c.settings;
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 16, maxWidth: 640})}>
      <div className={style({display: 'flex', gap: 12, alignItems: 'center', flexWrap: 'wrap'})}>
        <StatusLight variant={st.variant}>{st.text}</StatusLight>
        <ButtonGroup>
          {!s.on && <Button variant="accent" isPending={busy} onPress={() => call(() => post('/api/capture/start'), 'Screen capture is on')}>Start recording</Button>}
          {s.on && c.status.state !== 'paused' && <Button variant="secondary" isPending={busy} onPress={() => call(() => post('/api/capture/pause', {minutes: 15}))}>Pause 15 minutes</Button>}
          {s.on && c.status.state !== 'paused' && <Button variant="secondary" isPending={busy} onPress={() => call(() => post('/api/capture/pause', {}))}>Pause</Button>}
          {s.on && c.status.state === 'paused' && <Button variant="accent" isPending={busy} onPress={() => call(() => post('/api/capture/resume'))}>Resume</Button>}
          {s.on && <Button variant="secondary" isPending={busy} onPress={() => call(() => post('/api/capture/stop'), 'Screen capture is off')}>Stop</Button>}
        </ButtonGroup>
      </div>
      {c.status.state === 'failed' && <InlineAlert variant="negative"><Heading>Screen capture can't record</Heading><Content>{c.status.error}</Content></InlineAlert>}
      {!c.platform.can_tell_front_app && !c.platform.leaves_windows_out && <InlineAlert variant="notice"><Heading>Excluded apps can't be told here</Heading><Content>On this computer Fusion can't see which app is in front, so the lists below don't stop recording. Pause instead when something private is on screen.</Content></InlineAlert>}
      <span className="fu-muted">{`Files go to ${c.folder}, in 5-minute pieces by default, and are transcribed and given keyframes like any recording.`}</span>
      {c.platform.leaves_windows_out && <span className="fu-muted">Recording with ScreenCaptureKit: windows of the apps and titles below are cut out of the picture, and everything else goes on being recorded.</span>}
      <Switch isSelected={s.audio} onChange={v => save({audio: v})}>Record the microphone too (for meetings)</Switch>
      {c.platform.system_audio && <Switch isSelected={s.system_audio} onChange={v => save({system_audio: v})}>Record the computer's sound too (the other side of a call, videos)</Switch>}
      {c.platform.screencapturekit_here && <Switch isSelected={s.engine === 'ffmpeg'} onChange={v => save({engine: v ? 'ffmpeg' : 'auto'})}>Record with ffmpeg instead (pauses while a private app is in front; no computer sound)</Switch>}
      <div className={style({display: 'flex', gap: 12, flexWrap: 'wrap', alignItems: 'end'})}>
        <NumberField label="Frames a second" value={s.fps} minValue={0.2} maxValue={30} step={0.5} onChange={v => Number.isFinite(v) && v !== s.fps && save({fps: v})} />
        <NumberField label="Minutes a file" value={s.segment_min} minValue={0.1} maxValue={120} step={1} onChange={v => Number.isFinite(v) && v !== s.segment_min && save({segment_min: v})} />
        <form onSubmit={e => { e.preventDefault(); save({keep_days: keep}); }} className={style({display: 'flex', gap: 8, alignItems: 'end'})}>
          <NumberField label="Keep files for (days, 0 forever)" value={keep} minValue={0} step={1} onChange={v => setKeep(Number.isFinite(v) ? v : 0)} />
          {keep !== s.keep_days && <Button type="submit" variant="secondary">Save</Button>}
        </form>
      </div>
      <form onSubmit={e => { e.preventDefault(); save({exclude_apps: lines(apps), exclude_titles: lines(titles)}); }} className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
        <TextArea label={c.platform.leaves_windows_out ? "Leave these apps' windows out of the recording (one a line)" : "Don't record while these apps are in front (one a line)"} value={apps} onChange={setApps} styles={style({width: 'full'})} />
        <TextArea label={c.platform.excludes_by_title ? "…or a window whose title has these words" : "…or a window whose title has these words (not on this computer yet: apps only)"} value={titles} onChange={setTitles} styles={style({width: 'full'})} />
        {(apps !== s.exclude_apps.join('\n') || titles !== s.exclude_titles.join('\n')) && <div><Button type="submit" variant="accent">Save the lists</Button></div>}
      </form>
    </div>
  );
}
