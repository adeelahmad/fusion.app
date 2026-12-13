// Small shared pieces: highlighted snippets, speaker chips, job progress, a play-from button.
import {Fragment, ReactNode} from 'react';
import {ActionButton} from '@react-spectrum/s2/ActionButton';
import {ProgressBar} from '@react-spectrum/s2/ProgressBar';
import {Button} from '@react-spectrum/s2/Button';
import {Text} from '@react-spectrum/s2/Text';
import {TooltipTrigger, Tooltip} from '@react-spectrum/s2/Tooltip';
import {ResponseStatus, ResponseStatusTitle, ResponseStatusPanel, ExecutionTrace, ExecutionTraceItem} from '@react-spectrum/ai';
import {analyze} from '@react-spectrum/ai/loader';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import Play from '@react-spectrum/s2/icons/Play';
import Pause from '@react-spectrum/s2/icons/Pause';
import {clock, unescape} from '../format';
import {describe, JobState} from '../jobs';
import {usePlayer, Track} from '../player';
import {usePalette} from '../theme';

const markStyle = style({backgroundColor: 'yellow-subtle', color: 'neutral', borderRadius: 'sm', paddingX: 2});

/** Search snippets come as text with <mark>…</mark> around the matches; only those tags are honoured. */
export function Marked({html}: {html: string}) {
  let parts = html.split(/(<mark>|<\/mark>)/);
  let out: ReactNode[] = [];
  let inMark = false;
  parts.forEach((p, i) => {
    if (p === '<mark>') {
      inMark = true;
    } else if (p === '</mark>') {
      inMark = false;
    } else if (p) {
      let text = unescape(p.replace(/<[^>]*>/g, ''));
      out.push(inMark ? <mark key={i} className={markStyle}>{text}</mark> : <Fragment key={i}>{text}</Fragment>);
    }
  });
  return <>{out}</>;
}

/** A coloured key and a name: the speaker's colour is the mark beside the text, never the text itself. */
export function SpeakerKey({name, slot, size = 'M'}: {name: string; slot: number | undefined; size?: 'S' | 'M'}) {
  let pal = usePalette();
  return (
    <span className={style({display: 'inline-flex', alignItems: 'center', gap: 8, minWidth: 0, font: 'ui'})}>
      <span aria-hidden style={{background: pal.slot(slot ?? 99), width: size === 'S' ? 8 : 10, height: size === 'S' ? 8 : 10}} className={style({borderRadius: 'full', flexShrink: 0})} />
      <span className={style({truncate: true})}>{name}</span>
    </span>
  );
}

/** Play a recording from a moment (and show pause while that very clip plays). */
export function PlayFrom({track, at, label, isQuiet = true}: {track: Track; at: number; label?: string; isQuiet?: boolean}) {
  let p = usePlayer();
  let here = p.track?.id === track.id && p.playing && Math.abs(p.time - at) < 30;
  return (
    <TooltipTrigger>
      <ActionButton
        size="S"
        isQuiet={isQuiet}
        styles={style({flexShrink: 0})}
        aria-label={here ? 'Pause' : `Play ${label || track.name} from ${clock(at)}`}
        onPress={() => (here ? p.pause() : p.play(track, Math.max(0, at - 0.5)))}>
        {here ? <Pause /> : <Play />}
        <Text>{clock(at)}</Text>
      </ActionButton>
      <Tooltip>{here ? 'Pause' : `Play from ${clock(at)}`}</Tooltip>
    </TooltipTrigger>
  );
}

/** What a running job is doing: the status line, a progress bar when it counts, and the steps so far. */
export function JobProgress({job, title, onCancel, done}: {job: JobState; title: string; onCancel?: () => void; done?: string}) {
  if (job.status === 'idle') {
    return null;
  }
  let steps = job.events.filter(e => ['call', 'tool', 'step', 'note', 'progress', 'log', 'retry', 'retrying'].includes(e.type)).slice(-12);
  let status: 'pending' | 'success' | 'failed' = job.status === 'running' ? 'pending' : job.status === 'done' ? 'success' : 'failed';
  let heading = job.status === 'running' ? `${title}: ${job.label || 'working'}` :
    job.status === 'done' ? (done || `${title}: done`) : job.status === 'cancelled' ? `${title}: stopped` : `${title}: ${job.error || 'failed'}`;
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8})}>
      <ResponseStatus status={status}>
        <ResponseStatusTitle pixelLoader={analyze}>{heading}</ResponseStatusTitle>
        {steps.length > 0 && (
          <ResponseStatusPanel>
            <ExecutionTrace>
              {steps.map((e, i) => (
                <ExecutionTraceItem key={i} status={i === steps.length - 1 && job.status === 'running' ? 'pending' : 'success'}>
                  {describe(e) || e.type}
                </ExecutionTraceItem>
              ))}
            </ExecutionTrace>
          </ResponseStatusPanel>
        )}
      </ResponseStatus>
      {job.status === 'running' && (
        <div className={style({display: 'flex', alignItems: 'center', gap: 12})}>
          {job.progress ? (
            <ProgressBar aria-label="Progress" value={job.progress.done} maxValue={job.progress.total} valueLabel={`${job.progress.done} of ${job.progress.total}`} styles={style({flexGrow: 1})} />
          ) : (
            <ProgressBar aria-label="Working" isIndeterminate styles={style({flexGrow: 1})} />
          )}
          {onCancel && <Button variant="secondary" size="S" onPress={onCancel}>Stop</Button>}
        </div>
      )}
      {job.status === 'running' && (
        <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>
          You can close this and go on working: it keeps running under Jobs, top right.
        </span>
      )}
    </div>
  );
}
