// How transcription goes: hours done per day, how fast the last recordings went, where the time goes (each
// stage of the pipeline), and the run going now (or the last one) over time: processor, graphics, memory, files.
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {useApi} from '../api';
import {Columns, Lines, RankBars} from './Charts';

const STAGE: Record<string, string> = {
  decode: 'Reading the file', quality: 'Checking the sound', restore: 'Repairing the audio', prepare: 'Preparing the audio',
  classify: 'Music check', speech_check: 'Finding speech', vad: 'Finding speech', whisper: 'Whisper (speech to text)',
  diarize: 'Telling speakers apart', voiceprints: 'Voiceprints', translate: 'Translation', tags: 'Tags'
};

const clockOf = (t: number) => new Date(t * 1000).toLocaleTimeString([], {hour: '2-digit', minute: '2-digit'});

function Chart({title, children, note}: {title: string; children: React.ReactNode; note?: string}) {
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 8, minWidth: 0})}>
      <span className={style({font: 'heading-xs'})}>{title}</span>
      {note && <span className={style({font: 'body-xs', color: 'neutral-subdued'})}>{note}</span>}
      {children}
    </div>
  );
}

export function RunCharts({series, live}: {series: any[]; live?: boolean}) {
  if (!series?.length) {
    return <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>No run yet since the API started: these fill in as one goes (a point every 10 seconds).</span>;
  }
  let step = Math.max(1, Math.ceil(series.length / 240));
  let pts = series.filter((_, i) => i % step === 0 || i === series.length - 1);
  let x = pts.map(p => clockOf(p.t));
  let have = (k: string) => pts.some(p => typeof p[k] === 'number');
  let col = (k: string) => pts.map(p => (typeof p[k] === 'number' ? p[k] : 0));
  let pct = [have('cpu_pct') && {name: 'Processor', values: col('cpu_pct')}, have('gpu_pct') && {name: 'Graphics', values: col('gpu_pct')}].filter(Boolean) as any[];
  let mem = [have('ram_used_gb') && {name: 'Memory in use', values: col('ram_used_gb')}, have('rss_gb') && {name: 'Fusion', values: col('rss_gb')},
    have('gpu_mem_gb') && {name: 'Graphics memory', values: col('gpu_mem_gb')}].filter(Boolean) as any[];
  return (
    <div className={style({display: 'grid', gridTemplateColumns: {default: '1fr', lg: 'repeat(2, minmax(0, 1fr))'}, gap: 24})}>
      <Chart title={live ? 'This run: files done' : 'The last run: files done'}>
        <Lines x={x} series={[{name: 'Files done', values: col('files')}]} valueLabel="files" height={180} />
      </Chart>
      {have('speed') && (
        <Chart title="Speed (× real time)" note="Hours of audio done per hour, so far in the run.">
          <Lines x={x} series={[{name: 'Speed', values: col('speed')}]} valueLabel="× real time" height={180} />
        </Chart>
      )}
      {!!pct.length && (
        <Chart title="Processor and graphics (%)">
          <Lines x={x} series={pct} valueLabel="%" height={180} />
        </Chart>
      )}
      {!!mem.length && (
        <Chart title="Memory (GB)">
          <Lines x={x} series={mem} valueLabel="GB" height={180} />
        </Chart>
      )}
    </div>
  );
}

export function Performance({days = 30}: {days?: number}) {
  let res = useApi<any>(`/api/system/performance?days=${days}`);
  let d = res.data;
  if (!d) {
    return <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>{res.error ? res.error.message : 'Loading…'}</span>;
  }
  let total = d.stages.reduce((a: number, s: any) => a + s.seconds, 0) || 1;
  let recent = (d.recent || []).slice(-40);
  return (
    <div className={style({display: 'flex', flexDirection: 'column', gap: 24})}>
      <div className={style({display: 'grid', gridTemplateColumns: {default: '1fr', lg: 'repeat(2, minmax(0, 1fr))'}, gap: 24})}>
        <Chart title={`Hours of recordings transcribed, last ${days} days`}>
          <Columns valueLabel="hours" height={200} format={v => (v >= 10 ? v.toFixed(0) : v.toFixed(1))}
            data={d.daily.map((x: any) => ({label: x.day.slice(5).replace('-', '/'), value: x.audio_h, detail: `${x.files} recordings, ${x.work_h.toFixed(1)} h of work`}))} />
        </Chart>
        <Chart title="How fast the last recordings went (× real time)" note="Length of the recording over the time its pipeline took.">
          {recent.length ? (
            <Columns valueLabel="× real time" height={200} slot={1} format={v => v.toFixed(1)}
              data={recent.map((r: any, i: number) => ({label: String(i + 1), value: r.speed || 0, detail: `${r.name} · ${Math.round(r.audio_s || 0)} s of audio in ${Math.round(r.work_s)} s`}))} />
          ) : <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>No timed recordings in this range.</span>}
        </Chart>
      </div>
      <Chart title="Where the time goes" note={`Share of the pipeline's time in each stage, over the last ${Math.min(200, d.recent.length)} recordings.`}>
        {d.stages.length ? (
          <RankBars valueLabel="% of the time" format={v => `${v.toFixed(0)}%`}
            items={d.stages.map((s: any) => ({label: STAGE[s.stage] || s.stage, value: (100 * s.seconds) / total}))} />
        ) : <span className={style({font: 'body-sm', color: 'neutral-subdued'})}>Nothing timed yet.</span>}
      </Chart>
      <RunCharts series={d.series} live={d.live} />
    </div>
  );
}
