// The archive at a glance. The one main thing is what's in it and where processing stands (a lifted card with the
// headline numbers and a status bar); then how it's used, day by day (one small chart a measure, each with its
// total and the change on the period before); how fast transcription runs; what's in it by month, speaker and
// language; what you open and search for; and the activity log.
import {useState} from 'react';
import {SegmentedControl, SegmentedControlItem} from '@react-spectrum/s2/SegmentedControl';
import {Picker, PickerItem} from '@react-spectrum/s2/Picker';
import {Button} from '@react-spectrum/s2/Button';
import {Link} from '@react-spectrum/s2/Link';
import {ToastQueue} from '@react-spectrum/s2/Toast';
import {style} from '@react-spectrum/s2/style' with {type: 'macro'};
import {del, qs, useApi} from '../api';
import {ago, hours, language, plural, stem} from '../format';
import {navigate} from '../router';
import {Columns, Meter, MiniColumns, RankBars, Tone} from '../components/Charts';
import {ErrorNote, Loading, Page, PageHeader, Section} from '../components/Page';
import {Welcome, welcomeDismissed} from '../components/Welcome';

const MEASURES: [string, string, (v: number) => string][] = [
  ['transcribed', 'Transcribed', v => v.toLocaleString()],
  ['audio_hours', 'Hours of audio transcribed', v => (v >= 10 ? v.toFixed(0) : v.toFixed(1))],
  ['added', 'Added', v => v.toLocaleString()],
  ['viewed', 'Viewed', v => v.toLocaleString()],
  ['played', 'Played', v => v.toLocaleString()],
  ['exported', 'Exported or downloaded', v => v.toLocaleString()],
  ['edited', 'Edited', v => v.toLocaleString()]
];
const ACTIONS = ['view', 'play', 'download', 'export', 'search', 'edit', 'ai', 'ask', 'collection', 'transcribed', 'reprocess', 'revert', 'forget'];
const KIND: Record<string, [string, Tone]> = {
  ok: ['Transcribed', 'good'], voices: ['Voices indexed', 'info'], 'no speech': ['No speech', 'grey'],
  unprocessed: ['Not yet', 'warn'], failed: ['Failed', 'bad'],
  // the file itself is broken (can't be decoded, 0 bytes): neutral, and never a failure (ADR-104)
  invalid: ['Invalid source files', 'grey']
};
/** Where a part of the processing bar opens: the failed and invalid ones on Watch, the rest in Search. */
const PICK: Record<string, string> = {failed: '/search?f.kind=failed', unprocessed: '/search?f.kind=unprocessed', invalid: '/watch?show=invalid#failed'};

/** A run's date, with its time when another run started the same day. */
function runLabel(started: number, runs: any[]) {
  let when = new Date(started * 1000);
  let day = when.toDateString();
  let shared = runs.filter(r => new Date(r.started * 1000).toDateString() === day).length > 1;
  return shared ? when.toLocaleString(undefined, {month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit'})
    : when.toLocaleDateString(undefined, {month: 'short', day: 'numeric'});
}

// what a run's files came to, in the order they're told; colours as the processing bar's
const OUTCOMES: [string, string, Tone][] = [
  ['transcribed', 'Transcribed', 'good'], ['reused', 'Already transcribed (the same recording)', 'grey'],
  ['skipped', 'Left as they were', 'grey'], ['voices', 'Voices only', 'info'], ['deferred', 'Waiting for another node', 'warn'],
  ['no_speech', 'No speech', 'grey'], ['not_run', 'Not got to', 'grey'], ['invalid', 'Invalid source files', 'grey'], ['failed', 'Failed', 'bad']
];
const TONE_VAR: Record<Tone, string> = {good: 'var(--fu-good)', warn: 'var(--fu-warn)', bad: 'var(--fu-bad)', grey: 'var(--fu-ink-3)', info: 'var(--fu-link)'};
const SHORT: Record<string, string> = {transcribed: 'transcribed', reused: 'already transcribed', skipped: 'left as they were',
  voices: 'voices only', deferred: 'waiting for another node', no_speech: 'no speech', not_run: 'not got to', invalid: 'invalid source files', failed: 'failed'};

function totalOutcomes(runs: any[]): Record<string, number> {
  let t: Record<string, number> = {};
  for (let r of runs) {
    for (let [k, v] of Object.entries(r.outcomes || {})) {
      t[k] = (t[k] || 0) + Number(v || 0);
    }
  }
  return t;
}

/** "50 files: 47 already transcribed, 3 failed" - what the files came to, the biggest first. */
function outcomeLine(o: Record<string, number>, files: number) {
  let parts = Object.entries(o).filter(([, v]) => v > 0).sort((a, b) => b[1] - a[1]).map(([k, v]) => `${v.toLocaleString()} ${SHORT[k] || k}`);
  return `${plural(files, 'file')}${parts.length ? ': ' + parts.join(', ') : ''}`;
}

function clock(s: number) {
  s = Math.round(s);
  return s >= 3600 ? `${Math.floor(s / 3600)} h ${Math.round((s % 3600) / 60)} min` : s >= 60 ? `${Math.floor(s / 60)} min ${s % 60} s` : `${s} s`;
}

function Delta({now, before, days}: {now: number; before: number; days: string}) {
  if (!before && !now) {
    return <span className="fu-delta">none in either period</span>;
  }
  if (!before) {
    return <span className="fu-delta" data-dir="up">{`new: none in the ${days} days before`}</span>;
  }
  let pct = Math.round(((now - before) / before) * 100);
  let dir = pct > 0 ? 'up' : pct < 0 ? 'down' : 'same';
  return (
    <span className="fu-delta" data-dir={dir} title={`The ${days} days before: ${before.toLocaleString()}`}>
      {pct === 0 ? 'same as before' : `${pct > 0 ? '▲' : '▼'} ${Math.abs(pct)}% on the ${days} days before`}
    </span>
  );
}

export default function DashboardPage() {
  let d = useApi<any>('/api/dashboard');
  let [days, setDays] = useState('30');
  let a = useApi<any>(`/api/analytics?days=${days}`);
  let [action, setAction] = useState<string>('');
  let feed = useApi<any[]>(`/api/activity${qs({limit: 40, action})}`);
  let [hideWelcome, setHideWelcome] = useState(welcomeDismissed);
  if (d.error) {
    return <Page><ErrorNote error={d.error} onRetry={d.reload} /></Page>;
  }
  if (!d.data) {
    return <Loading />;
  }
  let t = d.data.totals;
  let kinds: any[] = d.data.by_kind || [];
  // invalid source files (broken files) are left out of the share: there is nothing in them to transcribe
  let invalid = Number(kinds.find(x => x.label === 'invalid')?.files || 0);
  let pct = t.files - invalid > 0 ? Math.round((t.transcribed / (t.files - invalid)) * 100) : 0;
  let series: any[] = a.data?.series || [];
  let runs: any[] = (d.data.runs || []).slice(-30);
  return (
    <Page>
      <PageHeader title="Dashboard" description="What's in the archive, how it's used, and how fast it's transcribed. Activity stays on this machine (Settings can turn it off)." />
      {!t.files && !hideWelcome && <Welcome onDismiss={() => setHideWelcome(true)} />}

      <Section attn="high" title="The archive">
        <div className="fu-kpis">
          <div className="fu-kpi"><span className="fu-kpilabel">Recordings</span><b className="fu-kpinum">{t.files.toLocaleString()}</b><span className="fu-kpidetail">{hours(t.hours * 3600)} of audio</span></div>
          <div className="fu-kpi"><span className="fu-kpilabel">Transcribed</span><b className="fu-kpinum">{`${pct}%`}</b><span className="fu-kpidetail">{`${t.transcribed.toLocaleString()} recordings, ${hours(t.transcribed_hours * 3600)}`}{invalid > 0 && <>{', '}<Link href="/watch?show=invalid#failed" isQuiet>{`${plural(invalid, 'invalid source file')} left out`}</Link></>}</span></div>
          <div className="fu-kpi"><span className="fu-kpilabel">People</span><b className="fu-kpinum">{(t.voices || 0).toLocaleString()}</b>
            <span className="fu-kpidetail">{t.unknown_voices ? <Link href="/people" isQuiet>{`${plural(t.unknown_voices, 'voice')} to name`}</Link> : 'every voice named'}</span></div>
          <div className="fu-kpi"><span className="fu-kpilabel">Edited by hand</span><b className="fu-kpinum">{(t.edited || 0).toLocaleString()}</b><span className="fu-kpidetail">{plural(t.segments || 0, 'line')} in all</span></div>
          <div className="fu-kpi"><span className="fu-kpilabel">AI notes</span><b className="fu-kpinum">{(t.ai_docs || 0).toLocaleString()}</b><span className="fu-kpidetail">summaries, reports, answers</span></div>
          <div className="fu-kpi"><span className="fu-kpilabel">Catalogue</span><b className="fu-kpinum">{`${t.db_mb}`}<span style={{fontSize: '1.25rem', fontWeight: 800}}> MB</span></b><span className="fu-kpidetail">on this machine</span></div>
        </div>
        <Meter label="Where processing stands" parts={Object.entries(KIND).map(([k, [label, tone]]) => ({
          label, tone, value: kinds.find(x => x.label === k)?.files || 0,
          onPick: PICK[k] ? () => navigate(PICK[k]) : undefined
        })).concat(kinds.filter(x => !(x.label in KIND)).map(x => ({label: String(x.label), tone: 'grey' as Tone, value: x.files, onPick: undefined})))} />
      </Section>

      <Section title="How it's used" description={`Day by day, the last ${days} days.`} actions={
        <SegmentedControl aria-label="Period" selectedKey={days} onSelectionChange={k => setDays(String(k))}>
          <SegmentedControlItem id="7">7 days</SegmentedControlItem>
          <SegmentedControlItem id="30">30 days</SegmentedControlItem>
          <SegmentedControlItem id="90">90 days</SegmentedControlItem>
          <SegmentedControlItem id="365">A year</SegmentedControlItem>
        </SegmentedControl>
      }>
        {a.error && <ErrorNote error={a.error} onRetry={a.reload} />}
        {!a.data ? <Loading /> : (
          <div className="fu-multiples">
            {MEASURES.map(([k, label, fmt]) => {
              let values = series.map(s => Number(s[k] || 0));
              let total = values.reduce((x, y) => x + y, 0);
              return (
                <div key={k} className="fu-multiple">
                  <header><h3>{label}</h3></header>
                  <b className="fu-mnum">{fmt(total)}</b>
                  <Delta now={total} before={Number(a.data.previous?.[k] || 0)} days={days} />
                  <MiniColumns days={series.map(s => s.day)} values={values} label={label} format={fmt} />
                </div>
              );
            })}
          </div>
        )}
      </Section>

      <Section title="Transcription runs" description={runs.length
        ? `The last ${runs.length === 1 ? 'run' : `${runs.length} runs`}: ${outcomeLine(totalOutcomes(runs), runs.reduce((a, r) => a + (r.files || 0), 0))}.`
        : 'None yet: runs show here once Fusion has transcribed something.'}>
        {runs.length > 0 && (
          <>
            <Meter label="What the runs' files came to" parts={OUTCOMES.map(([k, label, tone]) => ({label, tone, value: totalOutcomes(runs)[k] || 0}))} />
            {runs.some(r => Number(r.audio_hours) > 0) && (
              <Columns valueLabel="hours of audio transcribed a run" format={v => `${v} h`} height={160}
                data={runs.map(r => ({label: runLabel(r.started, runs), value: Number(r.audio_hours || 0),
                  detail: `${plural(r.files || 0, 'file')}${r.x_realtime ? ` at ${r.x_realtime}× real time` : ''}${r.failed ? `, ${r.failed} failed` : ''}${r.gpu_busy_pct != null ? `, GPU busy ${r.gpu_busy_pct}%` : ''}`}))} />
            )}
            <div className="fu-runs" role="list" aria-label="The latest runs">
              {[...runs].reverse().slice(0, 12).map(r => (
                <div key={r.id} role="listitem" className="fu-run">
                  <span className="fu-runwhen">{runLabel(r.started, runs)}</span>
                  <div className="fu-meterbar" aria-hidden>
                    {OUTCOMES.map(([k, label, tone]) => (r.outcomes?.[k] || 0) > 0 &&
                      <span key={k} style={{flexGrow: r.outcomes[k], background: TONE_VAR[tone]}} title={`${label}: ${r.outcomes[k]}`} />)}
                  </div>
                  <span className="fu-runwhat">{outcomeLine(r.outcomes || {}, r.files || 0)}{Number(r.audio_hours) > 0
                    ? ` · ${r.audio_hours} h of audio${r.x_realtime ? ` at ${r.x_realtime}× real time` : ''}` : ''}{r.seconds ? ` · took ${clock(r.seconds)}` : ''}</span>
                </div>
              ))}
            </div>
          </>
        )}
      </Section>

      <div className="fu-grid2">
        <Section title="Recordings by month">
          <Columns data={(d.data.by_month || []).map((m: any) => ({label: m.label, value: m.files, detail: hours(m.hours * 3600)}))} valueLabel="recordings" height={180} />
        </Section>
        <Section title="Who speaks most">
          <RankBars items={(d.data.top_voices || []).map((v: any) => ({label: v.label, value: v.minutes}))} valueLabel="minutes"
            format={v => `${v} min`} onPick={n => navigate(`/people/${encodeURIComponent(n)}`)} />
        </Section>
        <Section title="Languages">
          <RankBars items={(d.data.by_language || []).map((v: any) => ({label: language(v.label) || 'unknown', value: v.files}))} valueLabel="recordings" />
        </Section>
        <Section title="Most viewed" description={a.data?.never_viewed ? `${plural(a.data.never_viewed, 'recording')} never opened.` : undefined}>
          {(a.data?.most_viewed || []).length ? (
            <RankBars items={(a.data?.most_viewed || []).map((m: any) => ({label: stem(m.name), value: m.views}))}
              valueLabel="views" onPick={label => {
                let m = (a.data?.most_viewed || []).find((x: any) => stem(x.name) === label);
                if (m) {
                  navigate(`/file/${m.id}`);
                }
              }} />
          ) : <p className="fu-muted" style={{margin: 0}}>Nothing opened in this period.</p>}
        </Section>
        <Section title="What you search for">
          {(a.data?.top_searches || []).length ? (
            <RankBars items={(a.data?.top_searches || []).map((s: any) => ({label: s.q, value: s.count}))} valueLabel="searches"
              onPick={q => navigate(`/search?q=${encodeURIComponent(q)}`)} />
          ) : <p className="fu-muted" style={{margin: 0}}>No searches in this period.</p>}
        </Section>
      </div>

      <Section attn="low" title="Activity log" actions={<>
        <Picker aria-label="Show" value={action} onChange={k => setAction(String(k))} styles={style({width: 200})}>
          {[<PickerItem key="all" id="">Everything</PickerItem>, ...ACTIONS.map(x => <PickerItem key={x} id={x}>{x}</PickerItem>)]}
        </Picker>
        <Button variant="secondary" size="S" onPress={async () => {
          let r = await del('/api/activity');
          ToastQueue.neutral(`Cleared ${plural(r.removed, 'entry', 'entries')}`, {timeout: 3000});
          feed.reload();
          a.reload();
        }}>Clear the log</Button>
      </>}>
        <div className="fu-feed">
          {(feed.data || []).map((e: any, i: number) => (
            <div key={i}>
              <span className="fu-muted">{ago(e.at)}</span>
              <b>{e.action}</b>
              <span style={{minWidth: 0, overflowWrap: 'anywhere'}}>
                {e.media_id ? <Link href={`/file/${e.media_id}`} isQuiet>{e.name ? stem(e.name) : `#${e.media_id}`}</Link> : null}
                {e.collection_id ? <Link href={`/collections/${e.collection_id}`} isQuiet>{e.collection || `collection ${e.collection_id}`}</Link> : null}
                {' '}<span className="fu-muted">{typeof e.detail === 'string' ? e.detail : e.detail ? Object.entries(e.detail).filter(([k]) => k !== 'ids').map(([k, v]) => `${k}: ${typeof v === 'object' ? JSON.stringify(v) : v}`).join(', ') : ''}</span>
              </span>
            </div>
          ))}
          {feed.data && !feed.data.length && <p className="fu-muted" style={{margin: 0}}>Nothing logged.</p>}
        </div>
      </Section>
    </Page>
  );
}
